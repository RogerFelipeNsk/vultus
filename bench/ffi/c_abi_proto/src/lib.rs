//! Host C ABI prototype calling the real T07 pipeline (`vultus-core` + `vultus-infer` `rt-tract`).

#![deny(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing,
    clippy::print_stdout,
    clippy::print_stderr
)]

use std::path::Path;

use vultus_core::error::{Error, ErrorCode};
use vultus_core::frame::{
    FrameOrientation, FramePlanes, FrameRef, PixelFormat, Rotation, YuvRange,
};
use vultus_core::model::{FaceDetector, ModelDescriptor, ModelId, ModelTask};
use vultus_infer::ThreadConfig;
use vultus_infer::align::SFACE_INPUT_SIZE;
use vultus_infer::blazeface::{BLAZEFACE_INPUT_SIZE, BlazeFaceScratch};
use vultus_infer::preprocess::{ChannelOrder, Normalization, preprocess_letterbox_nchw_into};
use vultus_infer::tract_rt::{TractBlazeFaceDetector, TractSfaceEmbedder};
use vultus_infer::yuv::FrameScratch;

/// Opaque engine owning loaded `tract` detector and embedder instances.
pub struct VultusProtoEngine {
    detector: TractBlazeFaceDetector,
    embedder: TractSfaceEmbedder,
}

/// Safe descriptor returned by frame preprocessing/analysis.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SafeFrameResult {
    pub upright_width: u32,
    pub upright_height: u32,
    pub tensor_len: u32,
    pub tensor_digest_fnv1a: u64,
    pub faces_detected: u32,
    pub top_bbox_x: f32,
    pub top_bbox_y: f32,
    pub top_bbox_w: f32,
    pub top_bbox_h: f32,
    pub top_confidence: f32,
    pub embedding_len: u32,
    pub embedding_digest_fnv1a: u64,
}

#[derive(Debug, Clone)]
struct SafeError {
    numeric_code: u32,
    code_str: &'static str,
    message: String,
    actionable_hint: Option<&'static str>,
}

impl From<Error> for SafeError {
    fn from(err: Error) -> Self {
        let code = err.code();
        Self {
            numeric_code: code.numeric_code(),
            code_str: code.as_str(),
            message: err.message().to_owned(),
            actionable_hint: code.actionable_hint(),
        }
    }
}

fn fnv1a_f32_slice(values: &[f32]) -> u64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for &v in values {
        for b in v.to_le_bytes() {
            hash ^= u64::from(b);
            hash = hash.wrapping_mul(0x0100_0000_01b3);
        }
    }
    hash
}

fn parse_sha256_hex(hex: &str) -> Result<[u8; 32], SafeError> {
    let trimmed = hex.trim();
    if trimmed.len() != 64 {
        return Err(SafeError::from(Error::new(
            ErrorCode::InferenceFailed,
            "SHA-256 esperado deve ter 64 caracteres hexadecimais",
        )));
    }
    let mut out = [0_u8; 32];
    let bytes = trimmed.as_bytes();
    for (i, slot) in out.iter_mut().enumerate() {
        let hi_idx = i * 2;
        let lo_idx = hi_idx + 1;
        let (Some(&hi_b), Some(&lo_b)) = (bytes.get(hi_idx), bytes.get(lo_idx)) else {
            return Err(SafeError::from(Error::new(
                ErrorCode::InferenceFailed,
                "SHA-256 inválido",
            )));
        };
        let hi = hex_nibble(hi_b).ok_or_else(|| {
            SafeError::from(Error::new(
                ErrorCode::InferenceFailed,
                "caractere hexadecimal inválido no SHA-256",
            ))
        })?;
        let lo = hex_nibble(lo_b).ok_or_else(|| {
            SafeError::from(Error::new(
                ErrorCode::InferenceFailed,
                "caractere hexadecimal inválido no SHA-256",
            ))
        })?;
        *slot = (hi << 4) | lo;
    }
    Ok(out)
}

const fn hex_nibble(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

fn map_pixel_format(code: u32) -> Result<PixelFormat, SafeError> {
    match code {
        0 => Ok(PixelFormat::Nv21),
        1 => Ok(PixelFormat::Nv12),
        2 => Ok(PixelFormat::I420),
        3 => Ok(PixelFormat::Yuv420888),
        4 => Ok(PixelFormat::Rgb8),
        5 => Ok(PixelFormat::Bgra8),
        _ => Err(SafeError::from(Error::new(
            ErrorCode::InvalidFrame,
            format!("formato de pixel desconhecido: {code}"),
        ))),
    }
}

fn map_yuv_range(code: u32) -> Result<YuvRange, SafeError> {
    match code {
        0 => Ok(YuvRange::Full),
        1 => Ok(YuvRange::Limited),
        _ => Err(SafeError::from(Error::new(
            ErrorCode::InvalidFrame,
            format!("faixa YUV desconhecida: {code}"),
        ))),
    }
}

#[allow(clippy::too_many_arguments)]
fn build_frame_ref<'a>(
    width: u32,
    height: u32,
    pixel_format: u32,
    yuv_range: u32,
    rotation_degrees: u16,
    mirrored: bool,
    timestamp_ns: u64,
    y: &'a [u8],
    y_stride: usize,
    u: &'a [u8],
    u_stride: usize,
    u_pixel_stride: usize,
    v: &'a [u8],
    v_stride: usize,
    v_pixel_stride: usize,
) -> Result<FrameRef<'a>, SafeError> {
    let format = map_pixel_format(pixel_format)?;
    let range = map_yuv_range(yuv_range)?;
    let rotation = Rotation::from_degrees(rotation_degrees).map_err(SafeError::from)?;

    let planes = match format {
        PixelFormat::Rgb8 | PixelFormat::Bgra8 => FramePlanes::Packed {
            data: y,
            row_stride: y_stride,
        },
        PixelFormat::Nv21 | PixelFormat::Nv12 => FramePlanes::SemiPlanar {
            y,
            y_stride,
            uv: u,
            uv_stride: u_stride,
        },
        PixelFormat::I420 => FramePlanes::Planar {
            y,
            y_stride,
            u,
            u_stride,
            v,
            v_stride,
        },
        PixelFormat::Yuv420888 => FramePlanes::Yuv420 {
            y,
            y_stride,
            u,
            u_stride,
            u_pixel_stride,
            v,
            v_stride,
            v_pixel_stride,
        },
        _ => {
            return Err(SafeError::from(Error::new(
                ErrorCode::InvalidFrame,
                "formato de pixel não suportado",
            )));
        }
    };

    let frame = FrameRef::from_planes(width, height, format, planes, rotation, timestamp_ns)
        .map_err(SafeError::from)?
        .with_orientation(FrameOrientation::new(rotation, mirrored))
        .with_yuv_range(range);

    Ok(frame)
}

fn load_engine_safe(
    bf_path: &str,
    bf_sha_hex: &str,
    sf_path: &str,
    sf_sha_hex: &str,
) -> Result<VultusProtoEngine, SafeError> {
    let bf_sha = parse_sha256_hex(bf_sha_hex)?;
    let sf_sha = parse_sha256_hex(sf_sha_hex)?;

    let bf_id = ModelId::new("blazeface-short-range", "v1").map_err(SafeError::from)?;
    let bf_desc = ModelDescriptor::new(
        bf_id,
        ModelTask::FaceDetection,
        bf_sha,
        BLAZEFACE_INPUT_SIZE,
        BLAZEFACE_INPUT_SIZE,
    )
    .map_err(SafeError::from)?;

    let sf_id = ModelId::new("sface-2021dec", "2021dec").map_err(SafeError::from)?;
    let sf_desc = ModelDescriptor::new(
        sf_id,
        ModelTask::FaceEmbedding,
        sf_sha,
        SFACE_INPUT_SIZE,
        SFACE_INPUT_SIZE,
    )
    .map_err(SafeError::from)?;

    let detector =
        TractBlazeFaceDetector::load(Path::new(bf_path), bf_desc, ThreadConfig::SingleThread)
            .map_err(|e| SafeError::from(Error::from(e)))?;
    let embedder =
        TractSfaceEmbedder::load(Path::new(sf_path), sf_desc, ThreadConfig::SingleThread)
            .map_err(|e| SafeError::from(Error::from(e)))?;

    Ok(VultusProtoEngine { detector, embedder })
}

fn preprocess_safe(frame: &FrameRef<'_>) -> Result<SafeFrameResult, SafeError> {
    let model_id = ModelId::new("blazeface-short-range", "v1").map_err(SafeError::from)?;
    let mut scratch = FrameScratch::new();
    let _tf = preprocess_letterbox_nchw_into(
        frame,
        BLAZEFACE_INPUT_SIZE,
        BLAZEFACE_INPUT_SIZE,
        ChannelOrder::Rgb,
        Normalization::MinusOneToOne,
        &model_id,
        &mut scratch.detector_nchw,
    )
    .map_err(|e| SafeError::from(Error::from(e)))?;

    let (uw, uh) = frame.upright_dimensions();
    let tensor_len = u32::try_from(scratch.detector_nchw.len()).unwrap_or(u32::MAX);
    let tensor_digest = fnv1a_f32_slice(&scratch.detector_nchw);

    Ok(SafeFrameResult {
        upright_width: uw,
        upright_height: uh,
        tensor_len,
        tensor_digest_fnv1a: tensor_digest,
        faces_detected: 0,
        top_bbox_x: 0.0,
        top_bbox_y: 0.0,
        top_bbox_w: 0.0,
        top_bbox_h: 0.0,
        top_confidence: 0.0,
        embedding_len: 0,
        embedding_digest_fnv1a: 0,
    })
}

fn analyze_safe(
    engine: &VultusProtoEngine,
    frame: &FrameRef<'_>,
) -> Result<SafeFrameResult, SafeError> {
    let mut frame_scratch = FrameScratch::new();
    let mut bf_scratch = BlazeFaceScratch::new();

    let _tf = preprocess_letterbox_nchw_into(
        frame,
        BLAZEFACE_INPUT_SIZE,
        BLAZEFACE_INPUT_SIZE,
        ChannelOrder::Rgb,
        Normalization::MinusOneToOne,
        engine.detector.descriptor().id(),
        &mut frame_scratch.detector_nchw,
    )
    .map_err(|e| SafeError::from(Error::from(e)))?;
    let tensor_len = u32::try_from(frame_scratch.detector_nchw.len()).unwrap_or(u32::MAX);
    let tensor_digest = fnv1a_f32_slice(&frame_scratch.detector_nchw);

    let faces = engine
        .detector
        .detect_with_keypoints_with_scratch(frame, &mut frame_scratch, &mut bf_scratch)
        .map_err(|e| SafeError::from(Error::from(e)))?;

    let (uw, uh) = frame.upright_dimensions();
    let faces_detected = u32::try_from(faces.len()).unwrap_or(u32::MAX);

    if let Some(top) = faces.first() {
        let emb = engine
            .embedder
            .embed_with_keypoints_with_scratch(frame, &top.keypoints, &mut frame_scratch)
            .map_err(|e| SafeError::from(Error::from(e)))?;
        let bbox = top.detection.bbox();
        Ok(SafeFrameResult {
            upright_width: uw,
            upright_height: uh,
            tensor_len,
            tensor_digest_fnv1a: tensor_digest,
            faces_detected,
            top_bbox_x: bbox.x(),
            top_bbox_y: bbox.y(),
            top_bbox_w: bbox.width(),
            top_bbox_h: bbox.height(),
            top_confidence: top.detection.confidence().value(),
            embedding_len: u32::try_from(emb.len()).unwrap_or(u32::MAX),
            embedding_digest_fnv1a: fnv1a_f32_slice(&emb),
        })
    } else {
        Ok(SafeFrameResult {
            upright_width: uw,
            upright_height: uh,
            tensor_len,
            tensor_digest_fnv1a: tensor_digest,
            faces_detected: 0,
            top_bbox_x: 0.0,
            top_bbox_y: 0.0,
            top_bbox_w: 0.0,
            top_bbox_h: 0.0,
            top_confidence: 0.0,
            embedding_len: 0,
            embedding_digest_fnv1a: 0,
        })
    }
}

#[allow(unsafe_code)]
mod ffi_boundary {
    use std::ffi::{CStr, CString, c_char};
    use std::panic::{AssertUnwindSafe, catch_unwind};
    use std::ptr;
    use std::slice;

    use super::{
        SafeError, SafeFrameResult, VultusProtoEngine, analyze_safe, build_frame_ref,
        load_engine_safe, preprocess_safe,
    };
    use vultus_core::error::{Error, ErrorCode};

    #[repr(C)]
    pub struct VultusFrameInput {
        pub width: u32,
        pub height: u32,
        pub pixel_format: u32,
        pub yuv_range: u32,
        pub rotation_degrees: u16,
        pub mirrored: bool,
        pub timestamp_ns: u64,
        pub y_ptr: *const u8,
        pub y_len: usize,
        pub y_stride: usize,
        pub u_ptr: *const u8,
        pub u_len: usize,
        pub u_stride: usize,
        pub u_pixel_stride: usize,
        pub v_ptr: *const u8,
        pub v_len: usize,
        pub v_stride: usize,
        pub v_pixel_stride: usize,
    }

    #[repr(C)]
    pub struct VultusFrameResult {
        pub upright_width: u32,
        pub upright_height: u32,
        pub tensor_len: u32,
        pub tensor_digest_fnv1a: u64,
        pub faces_detected: u32,
        pub top_bbox_x: f32,
        pub top_bbox_y: f32,
        pub top_bbox_w: f32,
        pub top_bbox_h: f32,
        pub top_confidence: f32,
        pub embedding_len: u32,
        pub embedding_digest_fnv1a: u64,
    }

    #[repr(C)]
    pub struct VultusProtoError {
        pub numeric_code: u32,
        pub code_str: *mut c_char,
        pub message: *mut c_char,
        pub actionable_hint: *mut c_char,
    }

    impl From<SafeFrameResult> for VultusFrameResult {
        fn from(r: SafeFrameResult) -> Self {
            Self {
                upright_width: r.upright_width,
                upright_height: r.upright_height,
                tensor_len: r.tensor_len,
                tensor_digest_fnv1a: r.tensor_digest_fnv1a,
                faces_detected: r.faces_detected,
                top_bbox_x: r.top_bbox_x,
                top_bbox_y: r.top_bbox_y,
                top_bbox_w: r.top_bbox_w,
                top_bbox_h: r.top_bbox_h,
                top_confidence: r.top_confidence,
                embedding_len: r.embedding_len,
                embedding_digest_fnv1a: r.embedding_digest_fnv1a,
            }
        }
    }

    fn alloc_c_string(s: &str) -> *mut c_char {
        let sanitized: String = s.chars().map(|c| if c == '\0' { ' ' } else { c }).collect();
        match CString::new(sanitized) {
            Ok(cs) => cs.into_raw(),
            Err(_) => ptr::null_mut(),
        }
    }

    // SAFETY: `out_error` must be either null or a valid, writable, aligned pointer to `VultusProtoError`.
    unsafe fn write_error(out_error: *mut VultusProtoError, err: &SafeError) {
        if out_error.is_null() {
            return;
        }
        let hint_ptr = err.actionable_hint.map_or(ptr::null_mut(), alloc_c_string);
        // SAFETY: caller guarantees `out_error` is valid and writable for a single `VultusProtoError`.
        unsafe {
            ptr::write(
                out_error,
                VultusProtoError {
                    numeric_code: err.numeric_code,
                    code_str: alloc_c_string(err.code_str),
                    message: alloc_c_string(&err.message),
                    actionable_hint: hint_ptr,
                },
            );
        }
    }

    // SAFETY: `out_error` must be null or writable.
    unsafe fn clear_error(out_error: *mut VultusProtoError) {
        if out_error.is_null() {
            return;
        }
        // SAFETY: caller guarantees `out_error` is valid and writable.
        unsafe {
            ptr::write(
                out_error,
                VultusProtoError {
                    numeric_code: 0,
                    code_str: ptr::null_mut(),
                    message: ptr::null_mut(),
                    actionable_hint: ptr::null_mut(),
                },
            );
        }
    }

    // SAFETY: `ptr` must be null or a valid NUL-terminated C string living for `'a`.
    unsafe fn cstr_to_str<'a>(ptr: *const c_char, field: &str) -> Result<&'a str, SafeError> {
        if ptr.is_null() {
            return Err(SafeError::from(Error::new(
                ErrorCode::InferenceFailed,
                format!("ponteiro nulo em `{field}`"),
            )));
        }
        // SAFETY: non-null C string pointer guaranteed valid and NUL-terminated by caller.
        unsafe { CStr::from_ptr(ptr) }.to_str().map_err(|_| {
            SafeError::from(Error::new(
                ErrorCode::InferenceFailed,
                format!("UTF-8 inválido em `{field}`"),
            ))
        })
    }

    // SAFETY: if `len > 0`, `ptr` must be non-null and valid for `len` bytes for `'a`.
    unsafe fn borrow_plane<'a>(
        ptr: *const u8,
        len: usize,
        field: &str,
    ) -> Result<&'a [u8], SafeError> {
        if len == 0 {
            return Ok(&[]);
        }
        if ptr.is_null() {
            return Err(SafeError::from(Error::new(
                ErrorCode::InvalidFrame,
                format!("buffer nulo com len={len} em `{field}`"),
            )));
        }
        // SAFETY: `ptr` is non-null and caller guarantees `len` readable bytes for `'a`.
        Ok(unsafe { slice::from_raw_parts(ptr, len) })
    }

    // SAFETY: `input` must point to a valid `VultusFrameInput` and its non-empty plane pointers
    // must be readable for their declared `*_len` bytes for the duration of this synchronous call.
    unsafe fn borrow_frame_from_input<'a>(
        input: &'a VultusFrameInput,
    ) -> Result<vultus_core::frame::FrameRef<'a>, SafeError> {
        // SAFETY: forwarded precondition on plane buffers for `'a`.
        let y = unsafe { borrow_plane(input.y_ptr, input.y_len, "y_ptr") }?;
        // SAFETY: forwarded precondition on plane buffers for `'a`.
        let u = unsafe { borrow_plane(input.u_ptr, input.u_len, "u_ptr") }?;
        // SAFETY: forwarded precondition on plane buffers for `'a`.
        let v = unsafe { borrow_plane(input.v_ptr, input.v_len, "v_ptr") }?;

        build_frame_ref(
            input.width,
            input.height,
            input.pixel_format,
            input.yuv_range,
            input.rotation_degrees,
            input.mirrored,
            input.timestamp_ns,
            y,
            input.y_stride,
            u,
            input.u_stride,
            input.u_pixel_stride,
            v,
            input.v_stride,
            input.v_pixel_stride,
        )
    }

    /// Creates a `VultusProtoEngine` verifying model SHA-256 digests.
    ///
    /// # Safety
    /// - `bf_path`, `bf_sha256_hex`, `sf_path`, `sf_sha256_hex` must be valid NUL-terminated UTF-8 C strings.
    /// - `out_engine` must be a valid writable pointer.
    /// - `out_error` must be null or a valid writable pointer.
    #[unsafe(no_mangle)]
    pub unsafe extern "C" fn vultus_proto_engine_create(
        bf_path: *const c_char,
        bf_sha256_hex: *const c_char,
        sf_path: *const c_char,
        sf_sha256_hex: *const c_char,
        out_engine: *mut *mut VultusProtoEngine,
        out_error: *mut VultusProtoError,
    ) -> i32 {
        // SAFETY: `out_error` precondition checked against null inside `clear_error`.
        unsafe { clear_error(out_error) };
        if out_engine.is_null() {
            let err = SafeError::from(Error::new(
                ErrorCode::InferenceFailed,
                "ponteiro nulo em `out_engine`",
            ));
            // SAFETY: `out_error` precondition.
            unsafe { write_error(out_error, &err) };
            return -1;
        }
        // SAFETY: `out_engine` is non-null and writable.
        unsafe { ptr::write(out_engine, ptr::null_mut()) };

        let res = catch_unwind(AssertUnwindSafe(|| {
            // SAFETY: string pointers guaranteed NUL-terminated for the duration of the call.
            let bf_p = unsafe { cstr_to_str(bf_path, "bf_path") }?;
            // SAFETY: string pointer guaranteed NUL-terminated.
            let bf_s = unsafe { cstr_to_str(bf_sha256_hex, "bf_sha256_hex") }?;
            // SAFETY: string pointer guaranteed NUL-terminated.
            let sf_p = unsafe { cstr_to_str(sf_path, "sf_path") }?;
            // SAFETY: string pointer guaranteed NUL-terminated.
            let sf_s = unsafe { cstr_to_str(sf_sha256_hex, "sf_sha256_hex") }?;
            load_engine_safe(bf_p, bf_s, sf_p, sf_s)
        }));

        match res {
            Ok(Ok(engine)) => {
                let boxed = Box::into_raw(Box::new(engine));
                // SAFETY: `out_engine` is non-null and writable.
                unsafe { ptr::write(out_engine, boxed) };
                0
            }
            Ok(Err(err)) => {
                // SAFETY: `out_error` precondition.
                unsafe { write_error(out_error, &err) };
                -1
            }
            Err(_) => {
                let err = SafeError::from(Error::new(
                    ErrorCode::InferenceFailed,
                    "panic capturado na fronteira FFI",
                ));
                // SAFETY: `out_error` precondition.
                unsafe { write_error(out_error, &err) };
                -1
            }
        }
    }

    /// Destroys an engine created by `vultus_proto_engine_create`.
    ///
    /// # Safety
    /// - `engine` must be null or a pointer returned by `vultus_proto_engine_create` not yet destroyed.
    #[unsafe(no_mangle)]
    pub unsafe extern "C" fn vultus_proto_engine_destroy(engine: *mut VultusProtoEngine) {
        if !engine.is_null() {
            // SAFETY: `engine` was allocated via `Box::into_raw` and has not been freed yet.
            drop(unsafe { Box::from_raw(engine) });
        }
    }

    /// Runs T07 frame validation and `128x128` preprocessing directly on borrowed buffers (zero-copy).
    ///
    /// # Safety
    /// - `input` and `out_result` must be valid readable/writable pointers (or non-null checked).
    /// - All non-empty plane pointers inside `input` must remain valid for the duration of the call.
    /// - `out_error` must be null or writable.
    #[unsafe(no_mangle)]
    pub unsafe extern "C" fn vultus_proto_preprocess_frame(
        input: *const VultusFrameInput,
        out_result: *mut VultusFrameResult,
        out_error: *mut VultusProtoError,
    ) -> i32 {
        // SAFETY: `out_error` precondition.
        unsafe { clear_error(out_error) };
        if input.is_null() || out_result.is_null() {
            let err = SafeError::from(Error::new(
                ErrorCode::InvalidFrame,
                "ponteiro nulo em `input` ou `out_result`",
            ));
            // SAFETY: `out_error` precondition.
            unsafe { write_error(out_error, &err) };
            return -1;
        }

        let res = catch_unwind(AssertUnwindSafe(|| {
            // SAFETY: `input` is non-null and valid for this synchronous call.
            let input_ref = unsafe { &*input };
            // SAFETY: caller guarantees plane pointers valid for this call.
            let frame = unsafe { borrow_frame_from_input(input_ref) }?;
            preprocess_safe(&frame)
        }));

        match res {
            Ok(Ok(ok)) => {
                // SAFETY: `out_result` is non-null and writable.
                unsafe { ptr::write(out_result, VultusFrameResult::from(ok)) };
                0
            }
            Ok(Err(err)) => {
                // SAFETY: `out_error` precondition.
                unsafe { write_error(out_error, &err) };
                -1
            }
            Err(_) => {
                let err = SafeError::from(Error::new(
                    ErrorCode::InferenceFailed,
                    "panic capturado na fronteira FFI",
                ));
                // SAFETY: `out_error` precondition.
                unsafe { write_error(out_error, &err) };
                -1
            }
        }
    }

    /// Runs full T07 pipeline (`detect -> align -> embed` in `tract`) directly on borrowed buffers (zero-copy).
    ///
    /// # Safety
    /// - `engine` must be a valid pointer returned by `vultus_proto_engine_create`.
    /// - `input` and `out_result` must be valid pointers; plane buffers valid for the call.
    /// - `out_error` must be null or writable.
    #[unsafe(no_mangle)]
    pub unsafe extern "C" fn vultus_proto_analyze_frame(
        engine: *const VultusProtoEngine,
        input: *const VultusFrameInput,
        out_result: *mut VultusFrameResult,
        out_error: *mut VultusProtoError,
    ) -> i32 {
        // SAFETY: `out_error` precondition.
        unsafe { clear_error(out_error) };
        if engine.is_null() || input.is_null() || out_result.is_null() {
            let err = SafeError::from(Error::new(
                ErrorCode::InvalidFrame,
                "ponteiro nulo em `engine`, `input` ou `out_result`",
            ));
            // SAFETY: `out_error` precondition.
            unsafe { write_error(out_error, &err) };
            return -1;
        }

        let res = catch_unwind(AssertUnwindSafe(|| {
            // SAFETY: `engine` is non-null and points to a live `VultusProtoEngine`.
            let engine_ref = unsafe { &*engine };
            // SAFETY: `input` is non-null and valid for this synchronous call.
            let input_ref = unsafe { &*input };
            // SAFETY: caller guarantees plane buffers remain valid during this call.
            let frame = unsafe { borrow_frame_from_input(input_ref) }?;
            analyze_safe(engine_ref, &frame)
        }));

        match res {
            Ok(Ok(ok)) => {
                // SAFETY: `out_result` is non-null and writable.
                unsafe { ptr::write(out_result, VultusFrameResult::from(ok)) };
                0
            }
            Ok(Err(err)) => {
                // SAFETY: `out_error` precondition.
                unsafe { write_error(out_error, &err) };
                -1
            }
            Err(_) => {
                let err = SafeError::from(Error::new(
                    ErrorCode::InferenceFailed,
                    "panic capturado na fronteira FFI",
                ));
                // SAFETY: `out_error` precondition.
                unsafe { write_error(out_error, &err) };
                -1
            }
        }
    }

    /// Frees strings owned by `VultusProtoError`.
    ///
    /// # Safety
    /// - `err` must be null or point to a `VultusProtoError` populated by this library.
    #[unsafe(no_mangle)]
    pub unsafe extern "C" fn vultus_proto_error_free(err: *mut VultusProtoError) {
        if err.is_null() {
            return;
        }
        // SAFETY: `err` is non-null and strings inside were allocated via `CString::into_raw`.
        unsafe {
            let e = &mut *err;
            if !e.code_str.is_null() {
                drop(CString::from_raw(e.code_str));
                e.code_str = ptr::null_mut();
            }
            if !e.message.is_null() {
                drop(CString::from_raw(e.message));
                e.message = ptr::null_mut();
            }
            if !e.actionable_hint.is_null() {
                drop(CString::from_raw(e.actionable_hint));
                e.actionable_hint = ptr::null_mut();
            }
            e.numeric_code = 0;
        }
    }
}

pub use ffi_boundary::*;
