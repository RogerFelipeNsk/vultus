//! Offline tests for YUV conversion, orientation/mirror semantics, independent `OpenCV`
//! reference vectors, deliberate negative fault injections, and hostile frame bounds.

#![forbid(unsafe_code)]
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::fs;
use std::path::Path;

use vultus_core::frame::{
    FrameOrientation, FramePlanes, FrameRef, PixelFormat, Rotation, YuvRange,
};
use vultus_core::model::{BoundingBox, InferenceErrorKind, ModelId};
use vultus_infer::align::align_face_112x112_into;
use vultus_infer::preprocess::{
    ChannelOrder, Normalization, Point2f, preprocess_letterbox_nchw_into,
};
use vultus_infer::yuv::{
    OrientationTransform, convert_frame_to_rgb_into, display_mirrored_bbox, display_mirrored_point,
};

struct RefVector {
    tag: String,
    format_code: u8,
    range_code: u8,
    rotation_deg: u16,
    mirrored: bool,
    width: u32,
    height: u32,
    y_stride: usize,
    uv_stride: usize,
    y: Vec<u8>,
    u: Vec<u8>,
    v: Vec<u8>,
    upright_w: u32,
    upright_h: u32,
    expected_rgb: Vec<u8>,
}

fn read_u16_le(bytes: &[u8], off: &mut usize) -> u16 {
    let v = u16::from_le_bytes([bytes[*off], bytes[*off + 1]]);
    *off += 2;
    v
}

fn read_u32_le(bytes: &[u8], off: &mut usize) -> u32 {
    let v = u32::from_le_bytes([
        bytes[*off],
        bytes[*off + 1],
        bytes[*off + 2],
        bytes[*off + 3],
    ]);
    *off += 4;
    v
}

fn load_opencv_vectors() -> Vec<RefVector> {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/data/yuv_opencv_vectors.bin");
    let raw =
        fs::read(&path).expect("yuv_opencv_vectors.bin deve existir (cargo xtask gen-yuv-vectors)");
    assert_eq!(&raw[0..4], b"VYUV");
    let mut off = 4_usize;
    let version = read_u16_le(&raw, &mut off);
    assert_eq!(version, 1);
    let count = usize::from(read_u16_le(&raw, &mut off));

    let mut out = Vec::with_capacity(count);
    for _ in 0..count {
        let tag_len = usize::from(read_u16_le(&raw, &mut off));
        let tag = String::from_utf8(raw[off..off + tag_len].to_vec()).unwrap();
        off += tag_len;
        let format_code = raw[off];
        let range_code = raw[off + 1];
        off += 2;
        let rotation_deg = read_u16_le(&raw, &mut off);
        let mirrored = raw[off] != 0;
        off += 1;
        let width = read_u32_le(&raw, &mut off);
        let height = read_u32_le(&raw, &mut off);
        let y_stride = read_u32_le(&raw, &mut off) as usize;
        let uv_stride = read_u32_le(&raw, &mut off) as usize;
        let y_len = read_u32_le(&raw, &mut off) as usize;
        let u_len = read_u32_le(&raw, &mut off) as usize;
        let v_len = read_u32_le(&raw, &mut off) as usize;
        let y = raw[off..off + y_len].to_vec();
        off += y_len;
        let u = raw[off..off + u_len].to_vec();
        off += u_len;
        let v = raw[off..off + v_len].to_vec();
        off += v_len;
        let upright_w = read_u32_le(&raw, &mut off);
        let upright_h = read_u32_le(&raw, &mut off);
        let rgb_len = read_u32_le(&raw, &mut off) as usize;
        let expected_rgb = raw[off..off + rgb_len].to_vec();
        off += rgb_len;
        out.push(RefVector {
            tag,
            format_code,
            range_code,
            rotation_deg,
            mirrored,
            width,
            height,
            y_stride,
            uv_stride,
            y,
            u,
            v,
            upright_w,
            upright_h,
            expected_rgb,
        });
    }
    assert_eq!(off, raw.len());
    out
}

fn build_frame(vec: &RefVector) -> FrameRef<'_> {
    let rot = Rotation::from_degrees(vec.rotation_deg).unwrap();
    let range = if vec.range_code == 0 {
        YuvRange::Full
    } else {
        YuvRange::Limited
    };
    let (format, planes) = match vec.format_code {
        0 => (
            PixelFormat::Nv21,
            FramePlanes::SemiPlanar {
                y: &vec.y,
                y_stride: vec.y_stride,
                uv: &vec.u,
                uv_stride: vec.uv_stride,
            },
        ),
        1 => (
            PixelFormat::Nv12,
            FramePlanes::SemiPlanar {
                y: &vec.y,
                y_stride: vec.y_stride,
                uv: &vec.u,
                uv_stride: vec.uv_stride,
            },
        ),
        2 => (
            PixelFormat::I420,
            FramePlanes::Planar {
                y: &vec.y,
                y_stride: vec.y_stride,
                u: &vec.u,
                u_stride: vec.uv_stride,
                v: &vec.v,
                v_stride: vec.uv_stride,
            },
        ),
        3 => (
            PixelFormat::Yuv420888,
            FramePlanes::Yuv420 {
                y: &vec.y,
                y_stride: vec.y_stride,
                u: &vec.u,
                u_stride: vec.uv_stride,
                u_pixel_stride: 2,
                v: &vec.v,
                v_stride: vec.uv_stride,
                v_pixel_stride: 2,
            },
        ),
        _ => {
            assert_eq!(vec.format_code, 4, "format_code inesperado");
            (
                PixelFormat::Yuv420888,
                FramePlanes::Yuv420 {
                    y: &vec.y,
                    y_stride: vec.y_stride,
                    u: &vec.u,
                    u_stride: vec.uv_stride,
                    u_pixel_stride: 1,
                    v: &vec.v,
                    v_stride: vec.uv_stride,
                    v_pixel_stride: 1,
                },
            )
        }
    };
    FrameRef::from_planes(vec.width, vec.height, format, planes, rot, 1)
        .unwrap()
        .with_mirrored(vec.mirrored)
        .with_yuv_range(range)
}

fn max_abs_diff_u8(a: &[u8], b: &[u8]) -> i32 {
    assert_eq!(a.len(), b.len());
    a.iter()
        .zip(b.iter())
        .map(|(&x, &y)| (i32::from(x) - i32::from(y)).abs())
        .max()
        .unwrap_or(0)
}

#[test]
fn matches_independent_opencv_vectors_within_one_level() {
    let model_id = ModelId::new("yuv-ref", "1.0.0").unwrap();
    let vectors = load_opencv_vectors();
    assert_eq!(vectors.len(), 32);

    let mut rgb_buf = Vec::new();
    let mut nchw_buf = Vec::new();

    for vec in &vectors {
        let frame = build_frame(vec);
        let (uw, uh) = convert_frame_to_rgb_into(&frame, &mut rgb_buf, &model_id).unwrap();
        assert_eq!((uw, uh), (vec.upright_w, vec.upright_h), "tag={}", vec.tag);

        let diff = max_abs_diff_u8(&rgb_buf, &vec.expected_rgb);
        assert!(
            diff <= 1,
            "vetor `{}` divergiu do OpenCV: max_abs_diff={diff} > 1",
            vec.tag
        );

        // Verify direct tensor sampling at 1:1 upright resolution also matches OpenCV within <= 1 level.
        let tf = preprocess_letterbox_nchw_into(
            &frame,
            uw,
            uh,
            ChannelOrder::Rgb,
            Normalization::RawZeroTo255,
            &model_id,
            &mut nchw_buf,
        )
        .unwrap();
        assert_eq!(tf.resized_dimensions(), (uw, uh));
        let plane = (uw * uh) as usize;
        let mut max_nchw_diff = 0_i32;
        #[allow(clippy::cast_possible_truncation)]
        for px in 0..plane {
            let r_got = nchw_buf[px].round() as i32;
            let g_got = nchw_buf[plane + px].round() as i32;
            let b_got = nchw_buf[2 * plane + px].round() as i32;
            let r_exp = i32::from(vec.expected_rgb[px * 3]);
            let g_exp = i32::from(vec.expected_rgb[px * 3 + 1]);
            let b_exp = i32::from(vec.expected_rgb[px * 3 + 2]);
            max_nchw_diff = max_nchw_diff
                .max((r_got - r_exp).abs())
                .max((g_got - g_exp).abs())
                .max((b_got - b_exp).abs());
        }
        assert!(
            max_nchw_diff <= 1,
            "amostragem direta NCHW em `{}` divergiu do OpenCV: max_diff={max_nchw_diff}",
            vec.tag
        );
    }
}

#[test]
fn deliberate_fault_injections_fail_loudly() {
    let model_id = ModelId::new("yuv-neg", "1.0.0").unwrap();
    let vectors = load_opencv_vectors();
    let mut rgb_buf = Vec::new();

    // 1. Swapped U <-> V (interpret NV21 buffer as NV12) MUST fail (> 100 levels).
    let nv21_vec = vectors
        .iter()
        .find(|v| v.tag == "nv21_full_rot0_nomirror")
        .unwrap();
    let swapped_uv_frame = FrameRef::from_planes(
        nv21_vec.width,
        nv21_vec.height,
        PixelFormat::Nv12,
        FramePlanes::SemiPlanar {
            y: &nv21_vec.y,
            y_stride: nv21_vec.y_stride,
            uv: &nv21_vec.u,
            uv_stride: nv21_vec.uv_stride,
        },
        Rotation::Deg0,
        1,
    )
    .unwrap();
    convert_frame_to_rgb_into(&swapped_uv_frame, &mut rgb_buf, &model_id).unwrap();
    let uv_diff = max_abs_diff_u8(&rgb_buf, &nv21_vec.expected_rgb);
    assert!(
        uv_diff > 100,
        "troca U<->V deveria falhar fortemente, obtido diff={uv_diff}"
    );

    // 2. Limited range treated as Full range MUST fail (> 15 levels).
    let limited_vec = vectors
        .iter()
        .find(|v| v.tag == "nv21_limited_rot0_nomirror")
        .unwrap();
    let wrong_range_frame = build_frame(limited_vec).with_yuv_range(YuvRange::Full);
    convert_frame_to_rgb_into(&wrong_range_frame, &mut rgb_buf, &model_id).unwrap();
    let range_diff = max_abs_diff_u8(&rgb_buf, &limited_vec.expected_rgb);
    assert!(
        range_diff > 15,
        "faixa Limited tratada como Full deveria falhar, obtido diff={range_diff}"
    );

    // 3. Double rotation (applying Deg90 twice on non-square sensor) MUST fail (> 100 levels & > 100 px).
    let rot90_vec = vectors
        .iter()
        .find(|v| v.tag == "yuv420_ps2_full_rot90_mirror")
        .unwrap();
    let correct_rot90 = build_frame(rot90_vec);
    convert_frame_to_rgb_into(&correct_rot90, &mut rgb_buf, &model_id).unwrap();
    let (w1, h1) = correct_rot90.upright_dimensions();
    // Apply Deg90 a second time to the already-upright RGB buffer:
    let double_rot_frame =
        FrameRef::from_contiguous(w1, h1, PixelFormat::Rgb8, &rgb_buf, Rotation::Deg90, 1).unwrap();
    let mut double_rgb = Vec::new();
    let (w2, h2) =
        convert_frame_to_rgb_into(&double_rot_frame, &mut double_rgb, &model_id).unwrap();
    assert_ne!((w2, h2), (rot90_vec.upright_w, rot90_vec.upright_h));
    let tf1 = OrientationTransform::new(
        640,
        480,
        FrameOrientation::new(Rotation::Deg90, false),
        &model_id,
    )
    .unwrap();
    let p_once = tf1.sensor_to_upright(100.0, 50.0);
    let tf2 = OrientationTransform::new(
        480,
        640,
        FrameOrientation::new(Rotation::Deg90, false),
        &model_id,
    )
    .unwrap();
    let p_twice = tf2.sensor_to_upright(p_once.x, p_once.y);
    assert!((p_once.x - p_twice.x).hypot(p_once.y - p_twice.y) > 100.0);

    // 4. Mirror ignored (`mirrored = false` on a `mirrored = true` buffer) MUST fail (> 100 levels & > 100 px).
    let ignored_mirror_frame = build_frame(rot90_vec).with_mirrored(false);
    convert_frame_to_rgb_into(&ignored_mirror_frame, &mut rgb_buf, &model_id).unwrap();
    let mir_diff = max_abs_diff_u8(&rgb_buf, &rot90_vec.expected_rgb);
    assert!(
        mir_diff > 100,
        "espelho ignorado deveria falhar fortemente, obtido diff={mir_diff}"
    );
    let tf_mir = OrientationTransform::new(
        640,
        480,
        FrameOrientation::new(Rotation::Deg90, true),
        &model_id,
    )
    .unwrap();
    let tf_nomir = OrientationTransform::new(
        640,
        480,
        FrameOrientation::new(Rotation::Deg90, false),
        &model_id,
    )
    .unwrap();
    let pm = tf_mir.sensor_to_upright(100.0, 50.0);
    let pnm = tf_nomir.sensor_to_upright(100.0, 50.0);
    assert!((pm.x - pnm.x).abs() > 300.0);
}

#[test]
fn coordinates_8_combinations_and_ui_display_mirrored() {
    let model_id = ModelId::new("coords", "1.0.0").unwrap();
    let (sw, sh) = (640_u32, 480_u32);
    let pts = [
        Point2f::new(0.0, 0.0),
        Point2f::new(640.0, 480.0),
        Point2f::new(100.0, 50.0),
        Point2f::new(512.25, 333.75),
    ];

    for rot in [
        Rotation::Deg0,
        Rotation::Deg90,
        Rotation::Deg180,
        Rotation::Deg270,
    ] {
        for mirrored in [false, true] {
            let tf =
                OrientationTransform::new(sw, sh, FrameOrientation::new(rot, mirrored), &model_id)
                    .unwrap();
            let (uw, uh) = tf.upright_dimensions();
            for &p in &pts {
                let u = tf.sensor_to_upright(p.x, p.y);
                let back = tf.upright_to_sensor(u.x, u.y);
                assert!((back.x - p.x).abs() <= 1e-4 && (back.y - p.y).abs() <= 1e-4);

                // UI mirror helper is an involution (applying twice returns real-scene coords).
                let ui = display_mirrored_point(uw, u);
                let real_again = display_mirrored_point(uw, ui);
                assert!((real_again.x - u.x).abs() <= 1e-4 && (real_again.y - u.y).abs() <= 1e-4);
                #[allow(clippy::cast_precision_loss)]
                {
                    assert!(u.y >= 0.0 && u.y <= uh as f32);
                }
            }

            let bbox = BoundingBox::new(40.0, 60.0, 120.0, 140.0).unwrap();
            let ui_bbox = display_mirrored_bbox(uw, bbox, &model_id).unwrap();
            let back_bbox = display_mirrored_bbox(uw, ui_bbox, &model_id).unwrap();
            assert!((back_bbox.x() - bbox.x()).abs() <= 1e-4);
            assert!((back_bbox.y() - bbox.y()).abs() <= 1e-4);
        }
    }
}

#[test]
fn hostile_yuv_edge_cases_never_panic() {
    let model_id = ModelId::new("hostile", "1.0.0").unwrap();
    // Minimal 2x2 overlapping YUV_420_888 with large row_stride padding
    let y = [16_u8; 2 * 64];
    let uv = [128_u8; 64];
    let frame = FrameRef::from_planes(
        2,
        2,
        PixelFormat::Yuv420888,
        FramePlanes::Yuv420 {
            y: &y,
            y_stride: 64,
            u: &uv[1..],
            u_stride: 64,
            u_pixel_stride: 2,
            v: &uv[..uv.len() - 1],
            v_stride: 64,
            v_pixel_stride: 2,
        },
        Rotation::Deg270,
        1,
    )
    .unwrap()
    .with_mirrored(true)
    .with_yuv_range(YuvRange::Limited);

    let mut rgb = Vec::new();
    let mut nchw = Vec::new();
    convert_frame_to_rgb_into(&frame, &mut rgb, &model_id).unwrap();
    preprocess_letterbox_nchw_into(
        &frame,
        128,
        128,
        ChannelOrder::Rgb,
        Normalization::MinusOneToOne,
        &model_id,
        &mut nchw,
    )
    .unwrap();

    // Non-finite keypoints return InvalidInput, never panic.
    let bad_kps = [Point2f::new(f32::NAN, 1.0); 6];
    let err = align_face_112x112_into(&frame, &bad_kps, ChannelOrder::Bgr, &model_id, &mut nchw)
        .unwrap_err();
    assert_eq!(err.kind(), InferenceErrorKind::InvalidInput);
}

#[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
fn quantize_u8(v: f64) -> u8 {
    v.round().clamp(0.0, 255.0) as u8
}

fn make_asymmetric_upright_rgb(width: u32, height: u32) -> Vec<u8> {
    let cols = usize::try_from(width).unwrap();
    let rows = usize::try_from(height).unwrap();
    let mut rgb = vec![0_u8; cols * rows * 3];
    let w_denom = f64::from(width - 1);
    let h_denom = f64::from(height - 1);
    let sigma2 = 2.0 * 18.0 * 18.0;

    for row in 0..rows {
        let yf = f64::from(u32::try_from(row).unwrap());
        let ny = yf / h_denom;
        for col in 0..cols {
            let xf = f64::from(u32::try_from(col).unwrap());
            let nx = xf / w_denom;

            let tl = (-((xf - 36.0).powi(2) + (yf - 28.0).powi(2)) / sigma2).exp();
            let tr = (-((xf - (w_denom - 36.0)).powi(2) + (yf - 28.0).powi(2)) / sigma2).exp();
            let bl = (-((xf - 36.0).powi(2) + (yf - (h_denom - 28.0)).powi(2)) / sigma2).exp();

            let red = 40.0 + 130.0 * nx + 25.0 * (1.0 - ny) + 55.0 * tl;
            let green = 45.0 + 125.0 * ny + 20.0 * nx * (1.0 - ny) + 55.0 * tr;
            let blue = 50.0 + 115.0 * (1.0 - nx) + 35.0 * ny + 55.0 * bl;

            let idx = (row * cols + col) * 3;
            rgb[idx] = quantize_u8(red);
            rgb[idx + 1] = quantize_u8(green);
            rgb[idx + 2] = quantize_u8(blue);
        }
    }
    rgb
}

fn encode_sensor_rgb_bt601_full(
    sensor_rgb: &[u8],
    width: u32,
    height: u32,
) -> (Vec<u8>, Vec<u8>, Vec<u8>) {
    let cols = usize::try_from(width).unwrap();
    let rows = usize::try_from(height).unwrap();
    let chroma_cols = cols / 2;
    let chroma_rows = rows / 2;
    let mut y_plane = vec![0_u8; cols * rows];
    let mut u_plane = vec![0_u8; chroma_cols * chroma_rows];
    let mut v_plane = vec![0_u8; chroma_cols * chroma_rows];

    for row in 0..rows {
        for col in 0..cols {
            let idx = (row * cols + col) * 3;
            let red = f64::from(sensor_rgb[idx]);
            let green = f64::from(sensor_rgb[idx + 1]);
            let blue = f64::from(sensor_rgb[idx + 2]);
            y_plane[row * cols + col] = quantize_u8(0.299 * red + 0.587 * green + 0.114 * blue);
        }
    }

    for cy in 0..chroma_rows {
        for cx in 0..chroma_cols {
            let mut r_sum = 0.0;
            let mut g_sum = 0.0;
            let mut b_sum = 0.0;
            for dy in 0..2 {
                for dx in 0..2 {
                    let idx = ((cy * 2 + dy) * cols + (cx * 2 + dx)) * 3;
                    r_sum += f64::from(sensor_rgb[idx]);
                    g_sum += f64::from(sensor_rgb[idx + 1]);
                    b_sum += f64::from(sensor_rgb[idx + 2]);
                }
            }
            let red = r_sum * 0.25;
            let green = g_sum * 0.25;
            let blue = b_sum * 0.25;
            u_plane[cy * chroma_cols + cx] =
                quantize_u8(128.0 - 0.168_736 * red - 0.331_264 * green + 0.5 * blue);
            v_plane[cy * chroma_cols + cx] =
                quantize_u8(128.0 + 0.5 * red - 0.418_688 * green - 0.081_312 * blue);
        }
    }

    (y_plane, u_plane, v_plane)
}

fn orient_upright_rgb_to_sensor(
    upright_rgb: &[u8],
    upright_w: u32,
    upright_h: u32,
    sensor_w: u32,
    sensor_h: u32,
    tf: &OrientationTransform,
) -> Vec<u8> {
    let uw = usize::try_from(upright_w).unwrap();
    let uh = usize::try_from(upright_h).unwrap();
    let sw = usize::try_from(sensor_w).unwrap();
    let sh = usize::try_from(sensor_h).unwrap();
    let mut sensor_rgb = vec![0_u8; sw * sh * 3];

    for uy in 0..uh {
        for ux in 0..uw {
            let (sx, sy) = tf.upright_px_to_sensor_px(ux, uy);
            let src = (uy * uw + ux) * 3;
            let dst = (sy * sw + sx) * 3;
            sensor_rgb[dst..dst + 3].copy_from_slice(&upright_rgb[src..src + 3]);
        }
    }
    sensor_rgb
}

fn max_abs_diff(a: &[f32], b: &[f32]) -> f32 {
    assert_eq!(a.len(), b.len());
    a.iter()
        .zip(b.iter())
        .fold(0.0_f32, |acc, (&x, &y)| acc.max((x - y).abs()))
}

struct OrientationRef<'a> {
    upright_rgb: &'a [u8],
    upright_w: u32,
    upright_h: u32,
    upright_kps: &'a [Point2f; 6],
    model_id: &'a ModelId,
    ref_det: &'a [f32],
    ref_align: &'a [f32],
}

fn assert_frame_tensors_match(label: &str, frame: &FrameRef<'_>, ref_data: &OrientationRef<'_>) {
    // Maximum allowed deviations vs upright Rgb8 reference from BT.601 8-bit quantization + 4:2:0 chroma subsampling:
    // - Detector 128x128 normalized [-1, 1]: <= 0.04 (~5 levels out of 255)
    // - Aligned 112x112 float [0, 255]:     <= 5.0 levels
    const MAX_DET_DIFF: f32 = 0.04;
    const MAX_ALIGN_DIFF: f32 = 5.0;

    let mut det_out = Vec::new();
    preprocess_letterbox_nchw_into(
        frame,
        128,
        128,
        ChannelOrder::Rgb,
        Normalization::MinusOneToOne,
        ref_data.model_id,
        &mut det_out,
    )
    .unwrap();
    let det_diff = max_abs_diff(&det_out, ref_data.ref_det);
    assert!(
        det_diff <= MAX_DET_DIFF,
        "{label} detector max diff {det_diff} > {MAX_DET_DIFF}"
    );

    let mut align_out = Vec::new();
    align_face_112x112_into(
        frame,
        ref_data.upright_kps,
        ChannelOrder::Bgr,
        ref_data.model_id,
        &mut align_out,
    )
    .unwrap();
    let align_diff = max_abs_diff(&align_out, ref_data.ref_align);
    assert!(
        align_diff <= MAX_ALIGN_DIFF,
        "{label} align max diff {align_diff} > {MAX_ALIGN_DIFF}"
    );
}

fn verify_orientation_nv21_and_420(rot: Rotation, mirrored: bool, ref_data: &OrientationRef<'_>) {
    let (sensor_w, sensor_h) = match rot {
        Rotation::Deg0 | Rotation::Deg180 => (ref_data.upright_w, ref_data.upright_h),
        Rotation::Deg90 | Rotation::Deg270 => (ref_data.upright_h, ref_data.upright_w),
    };
    let sensor_cols = usize::try_from(sensor_w).unwrap();
    let sensor_rows = usize::try_from(sensor_h).unwrap();

    let tf = OrientationTransform::new(
        sensor_w,
        sensor_h,
        FrameOrientation::new(rot, mirrored),
        ref_data.model_id,
    )
    .unwrap();
    let sensor_rgb = orient_upright_rgb_to_sensor(
        ref_data.upright_rgb,
        ref_data.upright_w,
        ref_data.upright_h,
        sensor_w,
        sensor_h,
        &tf,
    );
    let (y_plane, u_plane, v_plane) = encode_sensor_rgb_bt601_full(&sensor_rgb, sensor_w, sensor_h);

    // 1) NV21 contiguous (V then U interleaved)
    let mut nv21 = Vec::with_capacity(y_plane.len() + u_plane.len() * 2);
    nv21.extend_from_slice(&y_plane);
    for (&v_val, &u_val) in v_plane.iter().zip(u_plane.iter()) {
        nv21.push(v_val);
        nv21.push(u_val);
    }
    let nv21_frame =
        FrameRef::from_contiguous(sensor_w, sensor_h, PixelFormat::Nv21, &nv21, rot, 1)
            .unwrap()
            .with_mirrored(mirrored)
            .with_yuv_range(YuvRange::Full);
    assert_frame_tensors_match(
        &format!("NV21 rot={rot:?} mirrored={mirrored}"),
        &nv21_frame,
        ref_data,
    );

    // 2) YUV_420_888 ps=2 overlapping U/V buffer with row-stride padding (+16 bytes)
    let y_stride = sensor_cols + 16;
    let uv_stride = sensor_cols + 16;
    let mut y_padded = vec![0_u8; sensor_rows * y_stride];
    for row in 0..sensor_rows {
        y_padded[row * y_stride..row * y_stride + sensor_cols]
            .copy_from_slice(&y_plane[row * sensor_cols..(row + 1) * sensor_cols]);
    }
    let chroma_cols = sensor_cols / 2;
    let chroma_rows = sensor_rows / 2;
    let mut uv_padded = vec![0_u8; chroma_rows * uv_stride];
    for cy in 0..chroma_rows {
        for cx in 0..chroma_cols {
            let base = cy * uv_stride + cx * 2;
            uv_padded[base] = u_plane[cy * chroma_cols + cx];
            uv_padded[base + 1] = v_plane[cy * chroma_cols + cx];
        }
    }
    let yuv420_frame = FrameRef::from_planes(
        sensor_w,
        sensor_h,
        PixelFormat::Yuv420888,
        FramePlanes::Yuv420 {
            y: &y_padded,
            y_stride,
            u: &uv_padded[..uv_padded.len() - 1],
            u_stride: uv_stride,
            u_pixel_stride: 2,
            v: &uv_padded[1..],
            v_stride: uv_stride,
            v_pixel_stride: 2,
        },
        rot,
        1,
    )
    .unwrap()
    .with_mirrored(mirrored)
    .with_yuv_range(YuvRange::Full);
    assert_frame_tensors_match(
        &format!("YUV_420_888 ps=2 rot={rot:?} mirrored={mirrored}"),
        &yuv420_frame,
        ref_data,
    );
}

#[test]
fn all_eight_orientations_match_upright_reference_tensors() {
    const UPRIGHT_W: u32 = 240;
    const UPRIGHT_H: u32 = 160;

    let model_id = ModelId::new("orient-tensor-check", "1.0.0").unwrap();
    let upright_rgb = make_asymmetric_upright_rgb(UPRIGHT_W, UPRIGHT_H);
    let upright_frame = FrameRef::from_contiguous(
        UPRIGHT_W,
        UPRIGHT_H,
        PixelFormat::Rgb8,
        &upright_rgb,
        Rotation::Deg0,
        1,
    )
    .unwrap();

    // Non-identity known similarity keypoints (rotated, translated, non-unit scale) inside 240x160 upright space.
    let upright_kps = [
        Point2f::new(88.0, 56.0),
        Point2f::new(146.0, 74.0),
        Point2f::new(110.0, 96.0),
        Point2f::new(100.0, 122.0),
        Point2f::new(66.0, 62.0),
        Point2f::new(166.0, 86.0),
    ];

    let mut ref_det = Vec::new();
    preprocess_letterbox_nchw_into(
        &upright_frame,
        128,
        128,
        ChannelOrder::Rgb,
        Normalization::MinusOneToOne,
        &model_id,
        &mut ref_det,
    )
    .unwrap();

    let mut ref_align = Vec::new();
    align_face_112x112_into(
        &upright_frame,
        &upright_kps,
        ChannelOrder::Bgr,
        &model_id,
        &mut ref_align,
    )
    .unwrap();

    let ref_data = OrientationRef {
        upright_rgb: &upright_rgb,
        upright_w: UPRIGHT_W,
        upright_h: UPRIGHT_H,
        upright_kps: &upright_kps,
        model_id: &model_id,
        ref_det: &ref_det,
        ref_align: &ref_align,
    };

    for rot in [
        Rotation::Deg0,
        Rotation::Deg90,
        Rotation::Deg180,
        Rotation::Deg270,
    ] {
        for mirrored in [false, true] {
            verify_orientation_nv21_and_420(rot, mirrored, &ref_data);
        }
    }
}
