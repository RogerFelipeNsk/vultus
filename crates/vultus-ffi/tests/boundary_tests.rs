//! Boundary, orientation, stride, size-limit, C ABI safety, and zero-retention tests (`AC2`).

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::cast_possible_truncation,
    clippy::similar_names,
    clippy::too_many_lines
)]

use std::ffi::{CStr, CString};
use std::path::Path;
use std::ptr;
use std::sync::Mutex;

use vultus_core::error::ErrorCode;
use vultus_core::frame::FrameOrientation;
use vultus_ffi::c_abi::{
    VultusFfiError, VultusFrameInput, VultusFrameResult, vultus_analyze_frame,
    vultus_engine_create, vultus_engine_create_detector, vultus_engine_destroy, vultus_error_free,
    vultus_ffi_version, vultus_preprocess_frame,
};
use vultus_ffi::engine::{VultusEngine, live_engine_count, preprocess_frame_only};
use vultus_ffi::frame::{FrameInput, build_frame_ref};

static ENGINE_TEST_LOCK: Mutex<()> = Mutex::new(());

fn make_asymmetric_rgb(width: usize, height: usize) -> Vec<u8> {
    let mut rgb = vec![16_u8; width * height * 3];
    for y in 0..height {
        for x in 0..width {
            let idx = (y * width + x) * 3;
            rgb[idx] = ((x * 17 + y * 5) % 200) as u8;
            rgb[idx + 1] = ((x * 3 + y * 29) % 200) as u8;
            rgb[idx + 2] = 40;
        }
    }
    for y in 1..3 {
        for x in 2..4 {
            let idx = (y * width + x) * 3;
            rgb[idx] = 250;
            rgb[idx + 1] = 20;
            rgb[idx + 2] = 20;
        }
    }
    rgb
}

fn transform_upright_to_sensor_rgb(
    upright: &[u8],
    upright_w: usize,
    upright_h: usize,
    rotation_deg: u16,
    mirrored: bool,
) -> (Vec<u8>, usize, usize) {
    let (sw, sh) = match rotation_deg {
        90 | 270 => (upright_h, upright_w),
        _ => (upright_w, upright_h),
    };
    let mut sensor = vec![0_u8; sw * sh * 3];
    for uy in 0..upright_h {
        for ux in 0..upright_w {
            let mx = if mirrored { upright_w - 1 - ux } else { ux };
            let (sx, sy) = match rotation_deg {
                90 => (uy, sh - 1 - mx),
                180 => (sw - 1 - mx, sh - 1 - uy),
                270 => (sw - 1 - uy, mx),
                _ => (mx, uy),
            };
            let src = (uy * upright_w + ux) * 3;
            let dst = (sy * sw + sx) * 3;
            sensor[dst..dst + 3].copy_from_slice(&upright[src..src + 3]);
        }
    }
    (sensor, sw, sh)
}

#[test]
fn asymmetric_fixture_matches_independent_upright_across_all_8_orientations() {
    let upright_w = 128_usize;
    let upright_h = 96_usize;
    let upright_rgb = make_asymmetric_rgb(upright_w, upright_h);

    let ref_input = FrameInput {
        width: upright_w as u32,
        height: upright_h as u32,
        pixel_format: 4,
        yuv_range: 0,
        rotation_degrees: 0,
        mirrored: false,
        timestamp_ns: 1,
        y_plane: &upright_rgb,
        y_stride: upright_w * 3,
        u_plane: &[],
        u_stride: 0,
        u_pixel_stride: 0,
        v_plane: &[],
        v_stride: 0,
        v_pixel_stride: 0,
    };
    let ref_frame = build_frame_ref(&ref_input).unwrap();
    let ref_out = preprocess_frame_only(&ref_frame).unwrap();
    assert_eq!(ref_out.upright_width, upright_w as u32);
    assert_eq!(ref_out.upright_height, upright_h as u32);
    assert_eq!(ref_out.tensor_len, 3 * 128 * 128);

    for rot in [0_u16, 90, 180, 270] {
        for mirrored in [false, true] {
            let (sensor_rgb, sw, sh) =
                transform_upright_to_sensor_rgb(&upright_rgb, upright_w, upright_h, rot, mirrored);
            let input = FrameInput {
                width: sw as u32,
                height: sh as u32,
                pixel_format: 4,
                yuv_range: 0,
                rotation_degrees: rot,
                mirrored,
                timestamp_ns: 42,
                y_plane: &sensor_rgb,
                y_stride: sw * 3,
                u_plane: &[],
                u_stride: 0,
                u_pixel_stride: 0,
                v_plane: &[],
                v_stride: 0,
                v_pixel_stride: 0,
            };
            let frame = build_frame_ref(&input).unwrap();
            let out = preprocess_frame_only(&frame).unwrap();
            assert_eq!(out.upright_width, upright_w as u32);
            assert_eq!(out.upright_height, upright_h as u32);
            assert_eq!(out.tensor_digest_fnv1a, ref_out.tensor_digest_fnv1a);

            if rot == 0 && mirrored {
                let wrong_mirror = FrameInput {
                    mirrored: false,
                    ..input
                };
                let wrong_out =
                    preprocess_frame_only(&build_frame_ref(&wrong_mirror).unwrap()).unwrap();
                assert_ne!(wrong_out.tensor_digest_fnv1a, ref_out.tensor_digest_fnv1a);
            }
        }
    }
    let _ = FrameOrientation::default();
}

#[test]
fn rejects_size_limits_strides_and_invalid_formats_without_panicking() {
    let valid_buf = vec![0xAA_u8; 64 * 64 * 3];

    for (w, h) in [(0_u32, 64_u32), (64, 0), (0, 0)] {
        let inp = FrameInput {
            width: w,
            height: h,
            pixel_format: 4,
            yuv_range: 0,
            rotation_degrees: 0,
            mirrored: false,
            timestamp_ns: 0,
            y_plane: &valid_buf,
            y_stride: 192,
            u_plane: &[],
            u_stride: 0,
            u_pixel_stride: 0,
            v_plane: &[],
            v_stride: 0,
            v_pixel_stride: 0,
        };
        let err = build_frame_ref(&inp).unwrap_err();
        assert_eq!(err.code(), ErrorCode::InvalidFrame);
        assert!(err.actionable_hint().is_some());
    }

    let min_inp = FrameInput {
        width: 1,
        height: 1,
        pixel_format: 4,
        yuv_range: 0,
        rotation_degrees: 0,
        mirrored: false,
        timestamp_ns: 0,
        y_plane: &[10, 20, 30],
        y_stride: 3,
        u_plane: &[],
        u_stride: 0,
        u_pixel_stride: 0,
        v_plane: &[],
        v_stride: 0,
        v_pixel_stride: 0,
    };
    let min_out = preprocess_frame_only(&build_frame_ref(&min_inp).unwrap()).unwrap();
    assert_eq!(min_out.upright_width, 1);
    assert_eq!(min_out.upright_height, 1);

    let odd_yuv = FrameInput {
        width: 3,
        height: 4,
        pixel_format: 0,
        yuv_range: 0,
        rotation_degrees: 0,
        mirrored: false,
        timestamp_ns: 0,
        y_plane: &valid_buf,
        y_stride: 4,
        u_plane: &valid_buf,
        u_stride: 4,
        u_pixel_stride: 2,
        v_plane: &[],
        v_stride: 0,
        v_pixel_stride: 0,
    };
    assert_eq!(
        build_frame_ref(&odd_yuv).unwrap_err().code(),
        ErrorCode::InvalidFrame
    );

    let overflow_inp = FrameInput {
        width: u32::MAX,
        height: 2,
        pixel_format: 4,
        yuv_range: 0,
        rotation_degrees: 0,
        mirrored: false,
        timestamp_ns: 0,
        y_plane: &valid_buf,
        y_stride: usize::MAX,
        u_plane: &[],
        u_stride: 0,
        u_pixel_stride: 0,
        v_plane: &[],
        v_stride: 0,
        v_pixel_stride: 0,
    };
    assert_eq!(
        build_frame_ref(&overflow_inp).unwrap_err().code(),
        ErrorCode::InvalidFrame
    );

    let bad_stride = FrameInput {
        width: 16,
        height: 16,
        pixel_format: 4,
        yuv_range: 0,
        rotation_degrees: 0,
        mirrored: false,
        timestamp_ns: 0,
        y_plane: &valid_buf,
        y_stride: 16,
        u_plane: &[],
        u_stride: 0,
        u_pixel_stride: 0,
        v_plane: &[],
        v_stride: 0,
        v_pixel_stride: 0,
    };
    assert_eq!(
        build_frame_ref(&bad_stride).unwrap_err().code(),
        ErrorCode::InvalidFrame
    );

    let bad_pstride = FrameInput {
        width: 16,
        height: 16,
        pixel_format: 3,
        yuv_range: 0,
        rotation_degrees: 0,
        mirrored: false,
        timestamp_ns: 0,
        y_plane: &valid_buf,
        y_stride: 16,
        u_plane: &valid_buf,
        u_stride: 16,
        u_pixel_stride: 3,
        v_plane: &valid_buf,
        v_stride: 16,
        v_pixel_stride: 2,
    };
    assert_eq!(
        build_frame_ref(&bad_pstride).unwrap_err().code(),
        ErrorCode::InvalidFrame
    );

    let bad_rot = FrameInput {
        width: 16,
        height: 16,
        pixel_format: 4,
        yuv_range: 0,
        rotation_degrees: 45,
        mirrored: false,
        timestamp_ns: 0,
        y_plane: &valid_buf,
        y_stride: 48,
        u_plane: &[],
        u_stride: 0,
        u_pixel_stride: 0,
        v_plane: &[],
        v_stride: 0,
        v_pixel_stride: 0,
    };
    assert_eq!(
        build_frame_ref(&bad_rot).unwrap_err().code(),
        ErrorCode::InvalidFrame
    );
}

#[test]
#[allow(unsafe_code)]
fn c_abi_handles_null_pointers_zero_retention_and_no_biometric_leak_in_errors() {
    let ver = unsafe { CStr::from_ptr(vultus_ffi_version()) }
        .to_str()
        .unwrap();
    assert_eq!(ver, "0.0.0");

    unsafe { vultus_engine_destroy(ptr::null_mut()) };

    let mut err = VultusFfiError {
        numeric_code: 0,
        code_str: ptr::null_mut(),
        message: ptr::null_mut(),
        actionable_hint: ptr::null_mut(),
    };
    let rc = unsafe { vultus_preprocess_frame(ptr::null(), ptr::null_mut(), &raw mut err) };
    assert_eq!(rc, -1);
    assert_eq!(err.numeric_code, ErrorCode::InvalidFrame.numeric_code());
    assert_eq!(
        unsafe { CStr::from_ptr(err.code_str) }.to_str().unwrap(),
        "VLT_INVALID_FRAME"
    );
    unsafe { vultus_error_free(&raw mut err) };
    assert!(err.code_str.is_null());

    let secret_payload = b"BIOMETRIC_SECRET_PIXEL_PAYLOAD_0xDEADBEEF".repeat(4);
    let bad_input = VultusFrameInput {
        width: 16,
        height: 16,
        pixel_format: 4,
        yuv_range: 0,
        rotation_degrees: 0,
        mirrored: false,
        timestamp_ns: 0,
        y_ptr: secret_payload.as_ptr(),
        y_len: secret_payload.len(),
        y_stride: 8,
        u_ptr: ptr::null(),
        u_len: 0,
        u_stride: 0,
        u_pixel_stride: 0,
        v_ptr: ptr::null(),
        v_len: 0,
        v_stride: 0,
        v_pixel_stride: 0,
    };
    let mut out_res = VultusFrameResult {
        upright_width: 0,
        upright_height: 0,
        tensor_len: 0,
        tensor_digest_fnv1a: 0,
        faces_detected: 0,
        top_bbox_x: 0.0,
        top_bbox_y: 0.0,
        top_bbox_w: 0.0,
        top_bbox_h: 0.0,
        top_confidence: 0.0,
        embedding_len: 0,
        embedding_digest_fnv1a: 0,
    };
    let rc2 =
        unsafe { vultus_preprocess_frame(&raw const bad_input, &raw mut out_res, &raw mut err) };
    assert_eq!(rc2, -1);
    let msg = unsafe { CStr::from_ptr(err.message) }.to_str().unwrap();
    assert!(!msg.contains("BIOMETRIC_SECRET"));
    unsafe { vultus_error_free(&raw mut err) };

    let mut owned = vec![128_u8; 8 * 8 * 3];
    let ok_input = VultusFrameInput {
        width: 8,
        height: 8,
        pixel_format: 4,
        yuv_range: 0,
        rotation_degrees: 90,
        mirrored: true,
        timestamp_ns: 77,
        y_ptr: owned.as_ptr(),
        y_len: owned.len(),
        y_stride: 24,
        u_ptr: ptr::null(),
        u_len: 0,
        u_stride: 0,
        u_pixel_stride: 0,
        v_ptr: ptr::null(),
        v_len: 0,
        v_stride: 0,
        v_pixel_stride: 0,
    };
    let rc3 =
        unsafe { vultus_preprocess_frame(&raw const ok_input, &raw mut out_res, &raw mut err) };
    assert_eq!(rc3, 0);
    assert_eq!(out_res.upright_width, 8);
    assert_eq!(out_res.upright_height, 8);
    owned.fill(0);
    drop(owned);

    let missing = CString::new("/nonexistent/vultus_missing.onnx").unwrap();
    let sha = CString::new("0".repeat(64)).unwrap();
    let mut eng = ptr::null_mut();
    let rc4 = unsafe {
        vultus_engine_create(
            missing.as_ptr(),
            sha.as_ptr(),
            missing.as_ptr(),
            sha.as_ptr(),
            &raw mut eng,
            &raw mut err,
        )
    };
    assert_eq!(rc4, -1);
    assert!(eng.is_null());
    assert_eq!(err.numeric_code, ErrorCode::InferenceFailed.numeric_code());
    assert!(err.actionable_hint.is_null());
    unsafe { vultus_error_free(&raw mut err) };

    let rc5 = unsafe {
        vultus_analyze_frame(
            ptr::null(),
            &raw const ok_input,
            &raw mut out_res,
            &raw mut err,
        )
    };
    assert_eq!(rc5, -1);
    unsafe { vultus_error_free(&raw mut err) };
}

#[test]
fn real_tract_engine_rejects_bad_sha_and_runs_if_models_cached() {
    let _guard = ENGINE_TEST_LOCK.lock().unwrap();
    let repo_root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .parent()
        .unwrap();
    let bf_path =
        repo_root.join("models/cache/blazeface-short-range-onnx/blaze_face_short_range.onnx");
    let sf_path =
        repo_root.join("models/cache/sface-2021dec-onnx/face_recognition_sface_2021dec.onnx");
    if !bf_path.is_file() || !sf_path.is_file() {
        return;
    }

    let bf_sha = "2d83bf713a7bf67b1d8d65b3d4eb297a4f1029bce51cf0d9f7723046648f10a7";
    let sf_sha = "0ba9fbfa01b5270c96627c4ef784da859931e02f04419c829e83484087c34e79";

    let err = VultusEngine::load(&bf_path, &"0".repeat(64), &sf_path, sf_sha)
        .err()
        .expect("expected SHA-256 verification failure");
    assert_eq!(err.code(), ErrorCode::InferenceFailed);
    assert_eq!(err.actionable_hint(), None);

    let engine = VultusEngine::load(&bf_path, bf_sha, &sf_path, sf_sha).unwrap();
    let y = vec![120_u8; 640 * 480];
    let uv = vec![128_u8; 640 * 240];
    let input = FrameInput {
        width: 640,
        height: 480,
        pixel_format: 0,
        yuv_range: 0,
        rotation_degrees: 90,
        mirrored: true,
        timestamp_ns: 123,
        y_plane: &y,
        y_stride: 640,
        u_plane: &uv,
        u_stride: 640,
        u_pixel_stride: 2,
        v_plane: &[],
        v_stride: 0,
        v_pixel_stride: 0,
    };
    let frame = build_frame_ref(&input).unwrap();
    let outcome = engine.analyze_frame(&frame).unwrap();
    assert_eq!(outcome.upright_width, 480);
    assert_eq!(outcome.upright_height, 640);
    assert_eq!(outcome.tensor_len, 3 * 128 * 128);
    assert_eq!(outcome.faces_detected, 0);
    assert!(outcome.embedding.is_none());
}

#[test]
#[allow(unsafe_code)]
fn detector_only_c_abi_lifecycle_and_drop_proof() {
    let _guard = ENGINE_TEST_LOCK.lock().unwrap();
    assert_eq!(live_engine_count(), 0);

    let mut err = VultusFfiError {
        numeric_code: 0,
        code_str: ptr::null_mut(),
        message: ptr::null_mut(),
        actionable_hint: ptr::null_mut(),
    };

    let rc_null = unsafe {
        vultus_engine_create_detector(ptr::null(), ptr::null(), ptr::null_mut(), &raw mut err)
    };
    assert_eq!(rc_null, -1);
    assert_eq!(err.numeric_code, ErrorCode::InferenceFailed.numeric_code());
    unsafe { vultus_error_free(&raw mut err) };

    let repo_root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .parent()
        .unwrap();
    let bf_path =
        repo_root.join("models/cache/blazeface-short-range-onnx/blaze_face_short_range.onnx");
    if !bf_path.is_file() {
        return;
    }
    let bf_sha = "2d83bf713a7bf67b1d8d65b3d4eb297a4f1029bce51cf0d9f7723046648f10a7";

    let c_path = CString::new(bf_path.to_str().unwrap()).unwrap();
    let c_bad_sha = CString::new("0".repeat(64)).unwrap();
    let c_good_sha = CString::new(bf_sha).unwrap();

    let mut eng = ptr::null_mut();
    let rc_bad_sha = unsafe {
        vultus_engine_create_detector(
            c_path.as_ptr(),
            c_bad_sha.as_ptr(),
            &raw mut eng,
            &raw mut err,
        )
    };
    assert_eq!(rc_bad_sha, -1);
    assert!(eng.is_null());
    assert_eq!(live_engine_count(), 0);
    unsafe { vultus_error_free(&raw mut err) };

    let rc_ok = unsafe {
        vultus_engine_create_detector(
            c_path.as_ptr(),
            c_good_sha.as_ptr(),
            &raw mut eng,
            &raw mut err,
        )
    };
    assert_eq!(rc_ok, 0);
    assert!(!eng.is_null());
    assert_eq!(live_engine_count(), 1);

    // Invalid call on live engine must fail cleanly and leave engine healthy
    let mut out_res = VultusFrameResult {
        upright_width: 0,
        upright_height: 0,
        tensor_len: 0,
        tensor_digest_fnv1a: 0,
        faces_detected: 0,
        top_bbox_x: 0.0,
        top_bbox_y: 0.0,
        top_bbox_w: 0.0,
        top_bbox_h: 0.0,
        top_confidence: 0.0,
        embedding_len: 0,
        embedding_digest_fnv1a: 0,
    };
    let bad_buf = [0_u8; 4];
    let bad_input = VultusFrameInput {
        width: 64,
        height: 64,
        pixel_format: 4,
        yuv_range: 0,
        rotation_degrees: 0,
        mirrored: false,
        timestamp_ns: 1,
        y_ptr: bad_buf.as_ptr(),
        y_len: bad_buf.len(),
        y_stride: 192,
        u_ptr: ptr::null(),
        u_len: 0,
        u_stride: 0,
        u_pixel_stride: 0,
        v_ptr: ptr::null(),
        v_len: 0,
        v_stride: 0,
        v_pixel_stride: 0,
    };
    let rc_bad_frame =
        unsafe { vultus_analyze_frame(eng, &raw const bad_input, &raw mut out_res, &raw mut err) };
    assert_eq!(rc_bad_frame, -1);
    assert_eq!(err.numeric_code, ErrorCode::InvalidFrame.numeric_code());
    unsafe { vultus_error_free(&raw mut err) };

    // Valid synthetic frame after error
    let y = vec![120_u8; 320 * 240];
    let uv = vec![128_u8; 320 * 120];
    let ok_input = VultusFrameInput {
        width: 320,
        height: 240,
        pixel_format: 1,
        yuv_range: 0,
        rotation_degrees: 0,
        mirrored: false,
        timestamp_ns: 2,
        y_ptr: y.as_ptr(),
        y_len: y.len(),
        y_stride: 320,
        u_ptr: uv.as_ptr(),
        u_len: uv.len(),
        u_stride: 320,
        u_pixel_stride: 2,
        v_ptr: ptr::null(),
        v_len: 0,
        v_stride: 0,
        v_pixel_stride: 0,
    };
    let rc_valid =
        unsafe { vultus_analyze_frame(eng, &raw const ok_input, &raw mut out_res, &raw mut err) };
    assert_eq!(rc_valid, 0);
    assert_eq!(out_res.faces_detected, 0);
    assert_eq!(out_res.embedding_len, 0);
    assert_eq!(out_res.embedding_digest_fnv1a, 0);

    unsafe { vultus_engine_destroy(eng) };
    assert_eq!(live_engine_count(), 0);
}
