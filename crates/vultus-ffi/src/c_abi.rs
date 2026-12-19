//! C ABI FFI boundary (`#[allow(unsafe_code)]` restricted strictly per FFI item).

use std::ffi::{CStr, CString, c_char};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::Path;
use std::ptr;
use std::slice;

use vultus_core::error::ErrorCode;

use crate::engine::{FrameAnalysisOutcome, VultusEngine, preprocess_frame_only};
use crate::error::FfiError;
use crate::frame::{FrameInput, build_frame_ref};

/// Opaque engine handle exposed across the C ABI.
pub struct VultusEngineHandle {
    inner: VultusEngine,
}

/// C-compatible input descriptor borrowing caller-owned pixel buffers (zero-copy).
#[repr(C)]
pub struct VultusFrameInput {
    /// Sensor frame width in pixels.
    pub width: u32,
    /// Sensor frame height in pixels.
    pub height: u32,
    /// Pixel format code (`0=NV21, 1=NV12, 2=I420, 3=YUV420_888, 4=RGB8, 5=BGRA8`).
    pub pixel_format: u32,
    /// YUV range code (`0=Full, 1=Limited`).
    pub yuv_range: u32,
    /// Clockwise rotation (`0`, `90`, `180`, `270`).
    pub rotation_degrees: u16,
    /// Whether sensor buffer is horizontally mirrored relative to real scene.
    pub mirrored: bool,
    /// Capture timestamp in nanoseconds.
    pub timestamp_ns: u64,
    /// Primary plane pointer.
    pub y_ptr: *const u8,
    /// Primary plane byte length.
    pub y_len: usize,
    /// Primary plane row stride in bytes.
    pub y_stride: usize,
    /// Secondary plane pointer (`U` or interleaved `UV`/`VU`).
    pub u_ptr: *const u8,
    /// Secondary plane byte length.
    pub u_len: usize,
    /// Secondary plane row stride in bytes.
    pub u_stride: usize,
    /// Secondary plane pixel stride in bytes.
    pub u_pixel_stride: usize,
    /// Tertiary plane pointer (`V`).
    pub v_ptr: *const u8,
    /// Tertiary plane byte length.
    pub v_len: usize,
    /// Tertiary plane row stride in bytes.
    pub v_stride: usize,
    /// Tertiary plane pixel stride in bytes.
    pub v_pixel_stride: usize,
}

/// C-compatible verification result returned without heap allocations.
#[repr(C)]
pub struct VultusFrameResult {
    /// Upright width after orientation normalization.
    pub upright_width: u32,
    /// Upright height after orientation normalization.
    pub upright_height: u32,
    /// Preprocessed tensor length in floats.
    pub tensor_len: u32,
    /// FNV-1a 64-bit digest over preprocessed tensor floats.
    pub tensor_digest_fnv1a: u64,
    /// Number of faces detected.
    pub faces_detected: u32,
    /// Top detection normalized bounding box `x`.
    pub top_bbox_x: f32,
    /// Top detection normalized bounding box `y`.
    pub top_bbox_y: f32,
    /// Top detection normalized bounding box `width`.
    pub top_bbox_w: f32,
    /// Top detection normalized bounding box `height`.
    pub top_bbox_h: f32,
    /// Top detection confidence score.
    pub top_confidence: f32,
    /// Embedding float count (`128` when a face was detected, `0` otherwise).
    pub embedding_len: u32,
    /// FNV-1a 64-bit digest over extracted embedding floats.
    pub embedding_digest_fnv1a: u64,
}

/// C-compatible typed error record (`REQ-CAP-009`). Must be released with [`vultus_error_free`].
#[repr(C)]
pub struct VultusFfiError {
    /// Stable numeric error code.
    pub numeric_code: u32,
    /// Stable string error code (`VLT_*`).
    pub code_str: *mut c_char,
    /// Diagnostic message.
    pub message: *mut c_char,
    /// Optional user-facing actionable hint (`NULL` when omitted).
    pub actionable_hint: *mut c_char,
}

impl From<FrameAnalysisOutcome> for VultusFrameResult {
    fn from(r: FrameAnalysisOutcome) -> Self {
        let emb_len = r
            .embedding
            .as_ref()
            .and_then(|e| u32::try_from(e.len()).ok())
            .unwrap_or(0);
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
            embedding_len: emb_len,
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

// SAFETY: `out_error` must be either null or a valid, writable, aligned pointer to `VultusFfiError`.
#[allow(unsafe_code)]
unsafe fn write_error(out_error: *mut VultusFfiError, err: &FfiError) {
    if out_error.is_null() {
        return;
    }
    let hint_ptr = err
        .actionable_hint()
        .map_or(ptr::null_mut(), alloc_c_string);
    // SAFETY: caller guarantees `out_error` is valid and writable.
    unsafe {
        ptr::write(
            out_error,
            VultusFfiError {
                numeric_code: err.numeric_code(),
                code_str: alloc_c_string(err.code_str()),
                message: alloc_c_string(err.message()),
                actionable_hint: hint_ptr,
            },
        );
    }
}

// SAFETY: `out_error` must be null or valid and writable.
#[allow(unsafe_code)]
unsafe fn clear_error(out_error: *mut VultusFfiError) {
    if out_error.is_null() {
        return;
    }
    // SAFETY: caller guarantees `out_error` is valid and writable.
    unsafe {
        ptr::write(
            out_error,
            VultusFfiError {
                numeric_code: 0,
                code_str: ptr::null_mut(),
                message: ptr::null_mut(),
                actionable_hint: ptr::null_mut(),
            },
        );
    }
}

// SAFETY: `ptr` must be null or a valid NUL-terminated C string living for `'a`.
#[allow(unsafe_code)]
unsafe fn cstr_to_str<'a>(ptr: *const c_char, field: &str) -> Result<&'a str, FfiError> {
    if ptr.is_null() {
        return Err(FfiError::new(
            ErrorCode::InferenceFailed,
            format!("ponteiro nulo em `{field}`"),
        ));
    }
    // SAFETY: non-null C string pointer guaranteed valid and NUL-terminated by caller.
    unsafe { CStr::from_ptr(ptr) }.to_str().map_err(|_| {
        FfiError::new(
            ErrorCode::InferenceFailed,
            format!("UTF-8 inválido em `{field}`"),
        )
    })
}

// SAFETY: if `len > 0`, `ptr` must be non-null and valid for `len` bytes for `'a`.
#[allow(unsafe_code)]
unsafe fn borrow_plane<'a>(ptr: *const u8, len: usize, field: &str) -> Result<&'a [u8], FfiError> {
    if len == 0 {
        return Ok(&[]);
    }
    if ptr.is_null() {
        return Err(FfiError::new(
            ErrorCode::InvalidFrame,
            format!("buffer nulo com len={len} em `{field}`"),
        ));
    }
    // SAFETY: `ptr` is non-null and caller guarantees `len` readable bytes for `'a`.
    Ok(unsafe { slice::from_raw_parts(ptr, len) })
}

// SAFETY: `input` and its non-empty plane pointers must remain valid for `'a`.
#[allow(unsafe_code)]
unsafe fn frame_input_from_c(input: &VultusFrameInput) -> Result<FrameInput<'_>, FfiError> {
    // SAFETY: forwarded plane buffer precondition for `'a`.
    let y_plane = unsafe { borrow_plane(input.y_ptr, input.y_len, "y_ptr") }?;
    // SAFETY: forwarded plane buffer precondition for `'a`.
    let u_plane = unsafe { borrow_plane(input.u_ptr, input.u_len, "u_ptr") }?;
    // SAFETY: forwarded plane buffer precondition for `'a`.
    let v_plane = unsafe { borrow_plane(input.v_ptr, input.v_len, "v_ptr") }?;

    Ok(FrameInput {
        width: input.width,
        height: input.height,
        pixel_format: input.pixel_format,
        yuv_range: input.yuv_range,
        rotation_degrees: input.rotation_degrees,
        mirrored: input.mirrored,
        timestamp_ns: input.timestamp_ns,
        y_plane,
        y_stride: input.y_stride,
        u_plane,
        u_stride: input.u_stride,
        u_pixel_stride: input.u_pixel_stride,
        v_plane,
        v_stride: input.v_stride,
        v_pixel_stride: input.v_pixel_stride,
    })
}

/// Returns the static NUL-terminated version string of `vultus-core`.
#[allow(unsafe_code)]
#[unsafe(no_mangle)]
pub extern "C" fn vultus_ffi_version() -> *const c_char {
    c"0.0.0".as_ptr()
}

/// Loads and verifies `BlazeFace` and `SFace` ONNX models into an opaque engine handle.
///
/// # Safety
/// - `bf_path`, `bf_sha256_hex`, `sf_path`, `sf_sha256_hex` must be NUL-terminated UTF-8 strings.
/// - `out_engine` must be a valid writable pointer; `out_error` must be null or writable.
#[allow(unsafe_code)]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn vultus_engine_create(
    bf_path: *const c_char,
    bf_sha256_hex: *const c_char,
    sf_path: *const c_char,
    sf_sha256_hex: *const c_char,
    out_engine: *mut *mut VultusEngineHandle,
    out_error: *mut VultusFfiError,
) -> i32 {
    // SAFETY: `out_error` checked for null inside `clear_error`.
    unsafe { clear_error(out_error) };
    if out_engine.is_null() {
        let err = FfiError::new(ErrorCode::InferenceFailed, "ponteiro nulo em `out_engine`");
        // SAFETY: `out_error` precondition.
        unsafe { write_error(out_error, &err) };
        return -1;
    }
    // SAFETY: `out_engine` is non-null and writable.
    unsafe { ptr::write(out_engine, ptr::null_mut()) };

    #[cfg(not(target_os = "ios"))]
    let res = catch_unwind(AssertUnwindSafe(|| {
        // SAFETY: C string preconditions guaranteed by caller for this call.
        let bf_p = unsafe { cstr_to_str(bf_path, "bf_path") }?;
        // SAFETY: C string precondition.
        let bf_s = unsafe { cstr_to_str(bf_sha256_hex, "bf_sha256_hex") }?;
        // SAFETY: C string precondition.
        let sf_p = unsafe { cstr_to_str(sf_path, "sf_path") }?;
        // SAFETY: C string precondition.
        let sf_s = unsafe { cstr_to_str(sf_sha256_hex, "sf_sha256_hex") }?;
        VultusEngine::load(Path::new(bf_p), bf_s, Path::new(sf_p), sf_s)
    }));
    #[cfg(target_os = "ios")]
    let res: std::thread::Result<Result<VultusEngine, FfiError>> = {
        let _ = (bf_path, bf_sha256_hex, sf_path, sf_sha256_hex);
        Ok(Err(FfiError::new(
            ErrorCode::InferenceFailed,
            "vultus_engine_create (BlazeFace+SFace) desabilitado no artefato iOS PoC; use vultus_engine_create_detector",
        )))
    };

    match res {
        Ok(Ok(inner)) => {
            let boxed = Box::into_raw(Box::new(VultusEngineHandle { inner }));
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
            let err = FfiError::new(
                ErrorCode::InferenceFailed,
                "panic capturado na fronteira FFI",
            );
            // SAFETY: `out_error` precondition.
            unsafe { write_error(out_error, &err) };
            -1
        }
    }
}

/// Loads and verifies only the `BlazeFace` ONNX detector into an opaque engine handle.
///
/// # Safety
/// - `bf_path` and `bf_sha256_hex` must be NUL-terminated UTF-8 strings.
/// - `out_engine` must be a valid writable pointer; `out_error` must be null or writable.
#[allow(unsafe_code)]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn vultus_engine_create_detector(
    bf_path: *const c_char,
    bf_sha256_hex: *const c_char,
    out_engine: *mut *mut VultusEngineHandle,
    out_error: *mut VultusFfiError,
) -> i32 {
    // SAFETY: `out_error` checked for null inside `clear_error`.
    unsafe { clear_error(out_error) };
    if out_engine.is_null() {
        let err = FfiError::new(ErrorCode::InferenceFailed, "ponteiro nulo em `out_engine`");
        // SAFETY: `out_error` precondition.
        unsafe { write_error(out_error, &err) };
        return -1;
    }
    // SAFETY: `out_engine` is non-null and writable.
    unsafe { ptr::write(out_engine, ptr::null_mut()) };

    let res = catch_unwind(AssertUnwindSafe(|| {
        // SAFETY: C string preconditions guaranteed by caller for this call.
        let bf_p = unsafe { cstr_to_str(bf_path, "bf_path") }?;
        // SAFETY: C string precondition.
        let bf_s = unsafe { cstr_to_str(bf_sha256_hex, "bf_sha256_hex") }?;
        VultusEngine::load_detector(Path::new(bf_p), bf_s)
    }));

    match res {
        Ok(Ok(inner)) => {
            let boxed = Box::into_raw(Box::new(VultusEngineHandle { inner }));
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
            let err = FfiError::new(
                ErrorCode::InferenceFailed,
                "panic capturado na fronteira FFI",
            );
            // SAFETY: `out_error` precondition.
            unsafe { write_error(out_error, &err) };
            -1
        }
    }
}

/// Destroys a handle created by [`vultus_engine_create`].
///
/// # Safety
/// - `engine` must be null or a live handle returned by [`vultus_engine_create`] not yet destroyed.
#[allow(unsafe_code)]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn vultus_engine_destroy(engine: *mut VultusEngineHandle) {
    if !engine.is_null() {
        // SAFETY: `engine` was created by `Box::into_raw` and is not yet freed.
        drop(unsafe { Box::from_raw(engine) });
    }
}

/// Validates and preprocesses a borrowed frame through T07's YUV/orientation pipeline (zero-copy).
///
/// # Safety
/// - `input` and `out_result` must be valid pointers (non-null checked).
/// - Non-empty plane pointers inside `input` must remain valid for the duration of this call.
/// - `out_error` must be null or writable.
#[allow(unsafe_code)]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn vultus_preprocess_frame(
    input: *const VultusFrameInput,
    out_result: *mut VultusFrameResult,
    out_error: *mut VultusFfiError,
) -> i32 {
    // SAFETY: `out_error` precondition.
    unsafe { clear_error(out_error) };
    if input.is_null() || out_result.is_null() {
        let err = FfiError::new(
            ErrorCode::InvalidFrame,
            "ponteiro nulo em `input` ou `out_result`",
        );
        // SAFETY: `out_error` precondition.
        unsafe { write_error(out_error, &err) };
        return -1;
    }

    let res = catch_unwind(AssertUnwindSafe(|| {
        // SAFETY: `input` is non-null and valid for this synchronous call.
        let input_ref = unsafe { &*input };
        // SAFETY: plane pointers remain valid for this call.
        let frame_in = unsafe { frame_input_from_c(input_ref) }?;
        let frame = build_frame_ref(&frame_in)?;
        preprocess_frame_only(&frame)
    }));

    match res {
        Ok(Ok(outcome)) => {
            // SAFETY: `out_result` is non-null and writable.
            unsafe { ptr::write(out_result, VultusFrameResult::from(outcome)) };
            0
        }
        Ok(Err(err)) => {
            // SAFETY: `out_error` precondition.
            unsafe { write_error(out_error, &err) };
            -1
        }
        Err(_) => {
            let err = FfiError::new(
                ErrorCode::InferenceFailed,
                "panic capturado na fronteira FFI",
            );
            // SAFETY: `out_error` precondition.
            unsafe { write_error(out_error, &err) };
            -1
        }
    }
}

/// Runs the full T07 pipeline (`detect -> align -> embed` in `tract`) on borrowed buffers (zero-copy).
///
/// # Safety
/// - `engine` must be a valid live handle returned by [`vultus_engine_create`].
/// - `input` and `out_result` must be valid pointers; plane buffers valid for the call.
/// - `out_error` must be null or writable.
#[allow(unsafe_code)]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn vultus_analyze_frame(
    engine: *const VultusEngineHandle,
    input: *const VultusFrameInput,
    out_result: *mut VultusFrameResult,
    out_error: *mut VultusFfiError,
) -> i32 {
    // SAFETY: `out_error` precondition.
    unsafe { clear_error(out_error) };
    if engine.is_null() || input.is_null() || out_result.is_null() {
        let err = FfiError::new(
            ErrorCode::InvalidFrame,
            "ponteiro nulo em `engine`, `input` ou `out_result`",
        );
        // SAFETY: `out_error` precondition.
        unsafe { write_error(out_error, &err) };
        return -1;
    }

    let res = catch_unwind(AssertUnwindSafe(|| {
        // SAFETY: `engine` points to a live handle for this call.
        let engine_ref = unsafe { &*engine };
        // SAFETY: `input` is non-null and valid for this call.
        let input_ref = unsafe { &*input };
        // SAFETY: plane pointers remain valid for this call.
        let frame_in = unsafe { frame_input_from_c(input_ref) }?;
        let frame = build_frame_ref(&frame_in)?;
        engine_ref.inner.analyze_frame(&frame)
    }));

    match res {
        Ok(Ok(outcome)) => {
            // SAFETY: `out_result` is non-null and writable.
            unsafe { ptr::write(out_result, VultusFrameResult::from(outcome)) };
            0
        }
        Ok(Err(err)) => {
            // SAFETY: `out_error` precondition.
            unsafe { write_error(out_error, &err) };
            -1
        }
        Err(_) => {
            let err = FfiError::new(
                ErrorCode::InferenceFailed,
                "panic capturado na fronteira FFI",
            );
            // SAFETY: `out_error` precondition.
            unsafe { write_error(out_error, &err) };
            -1
        }
    }
}

/// Frees C strings allocated inside [`VultusFfiError`].
///
/// # Safety
/// - `err` must be null or point to a [`VultusFfiError`] initialized by this crate.
#[allow(unsafe_code)]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn vultus_error_free(err: *mut VultusFfiError) {
    if err.is_null() {
        return;
    }
    // SAFETY: `err` is non-null and strings inside were allocated with `CString::into_raw`.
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
