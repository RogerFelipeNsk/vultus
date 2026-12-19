//! Android JNI FFI boundary (`#[allow(unsafe_code)]` restricted strictly per FFI item).

use std::collections::HashMap;
use std::path::Path;
use std::slice;
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

use jni::errors::{Error as JniError, ErrorPolicy};
use jni::objects::{
    JByteArray, JByteBuffer, JClass, JIntArray, JLongArray, JObject, JString, JThrowable, JValue,
};
use jni::sys::{jboolean, jfloat, jint, jlong};
use jni::{Env, EnvUnowned, jni_sig, jni_str};
use vultus_core::error::ErrorCode;

use crate::auto_capture_bridge;
use crate::engine::{FrameAnalysisOutcome, VultusEngine, preprocess_frame_only};
use crate::error::FfiError;
use crate::frame::{FrameInput, build_frame_ref};

static ENGINE_REGISTRY: OnceLock<Mutex<HashMap<i64, Arc<VultusEngine>>>> = OnceLock::new();
static NEXT_HANDLE: AtomicI64 = AtomicI64::new(1);

fn registry() -> &'static Mutex<HashMap<i64, Arc<VultusEngine>>> {
    ENGINE_REGISTRY.get_or_init(|| Mutex::new(HashMap::new()))
}

struct JniBridgeError(FfiError);

impl From<FfiError> for JniBridgeError {
    fn from(err: FfiError) -> Self {
        Self(err)
    }
}

impl From<JniError> for JniBridgeError {
    fn from(err: JniError) -> Self {
        Self(FfiError::new(
            ErrorCode::InferenceFailed,
            format!("erro JNI: {err}"),
        ))
    }
}

struct VultusErrorPolicy;

impl<T: Default> ErrorPolicy<T, JniBridgeError> for VultusErrorPolicy {
    type Captures<'unowned_env_local: 'native_method, 'native_method> = ();

    fn on_error<'unowned_env_local: 'native_method, 'native_method>(
        env: &mut Env<'unowned_env_local>,
        _cap: &mut Self::Captures<'unowned_env_local, 'native_method>,
        err: JniBridgeError,
    ) -> jni::errors::Result<T> {
        if env.exception_check() {
            return Ok(T::default());
        }
        throw_vultus_exception(env, &err.0);
        Ok(T::default())
    }

    fn on_panic<'unowned_env_local: 'native_method, 'native_method>(
        env: &mut Env<'unowned_env_local>,
        _cap: &mut Self::Captures<'unowned_env_local, 'native_method>,
        _payload: Box<dyn std::any::Any + Send + 'static>,
    ) -> jni::errors::Result<T> {
        if env.exception_check() {
            return Ok(T::default());
        }
        let err = FfiError::new(
            ErrorCode::InferenceFailed,
            "panic capturado na fronteira JNI",
        );
        throw_vultus_exception(env, &err);
        Ok(T::default())
    }
}

fn throw_vultus_exception(env: &mut Env<'_>, err: &FfiError) {
    let Ok(code_str_j) = JString::from_str(env, err.code_str()) else {
        let _ = env.throw_new(
            jni_str!("java/lang/RuntimeException"),
            jni_str!("Vultus FFI error"),
        );
        return;
    };
    let Ok(msg_j) = JString::from_str(env, err.message()) else {
        let _ = env.throw_new(
            jni_str!("java/lang/RuntimeException"),
            jni_str!("Vultus FFI error"),
        );
        return;
    };
    let hint_obj: JObject<'_> = match err.actionable_hint() {
        Some(hint) => match JString::from_str(env, hint) {
            Ok(s) => JObject::from(s),
            Err(_) => JObject::null(),
        },
        None => JObject::null(),
    };
    let numeric = i32::try_from(err.numeric_code()).unwrap_or(i32::MAX);

    if let Ok(exc_obj) = env.new_object(
        jni_str!("com/vultus/sdk/VultusException"),
        jni_sig!("(ILjava/lang/String;Ljava/lang/String;Ljava/lang/String;)V"),
        &[
            JValue::Int(numeric),
            JValue::Object(code_str_j.as_ref()),
            JValue::Object(msg_j.as_ref()),
            JValue::Object(&hint_obj),
        ],
    ) && let Ok(throwable) = env.cast_local::<JThrowable>(exc_obj)
    {
        let _ = env.throw(throwable);
    } else {
        let _ = env.throw_new(
            jni_str!("java/lang/RuntimeException"),
            jni_str!("VultusException"),
        );
    }
}

fn jstring_to_rust(env: &Env<'_>, s: &JString<'_>, field: &str) -> Result<String, JniBridgeError> {
    if s.is_null() {
        return Err(JniBridgeError(FfiError::new(
            ErrorCode::InferenceFailed,
            format!("string JNI nula em `{field}`"),
        )));
    }
    let chars = s.mutf8_chars(env).map_err(|e| {
        JniBridgeError(FfiError::new(
            ErrorCode::InferenceFailed,
            format!("falha ao ler string `{field}`: {e}"),
        ))
    })?;
    Ok(chars.to_str().into_owned())
}

fn to_u32(val: jint, field: &str) -> Result<u32, JniBridgeError> {
    u32::try_from(val).map_err(|_| {
        JniBridgeError(FfiError::new(
            ErrorCode::InvalidFrame,
            format!("valor negativo inválido em `{field}`: {val}"),
        ))
    })
}

fn to_u16(val: jint, field: &str) -> Result<u16, JniBridgeError> {
    u16::try_from(val).map_err(|_| {
        JniBridgeError(FfiError::new(
            ErrorCode::InvalidFrame,
            format!("rotação inválida em `{field}`: {val}"),
        ))
    })
}

fn to_usize(val: jint, field: &str) -> Result<usize, JniBridgeError> {
    usize::try_from(val).map_err(|_| {
        JniBridgeError(FfiError::new(
            ErrorCode::InvalidFrame,
            format!("tamanho/deslocamento negativo inválido em `{field}`: {val}"),
        ))
    })
}

fn to_u64_ts(val: jlong) -> Result<u64, JniBridgeError> {
    u64::try_from(val).map_err(|_| {
        JniBridgeError(FfiError::new(
            ErrorCode::InvalidFrame,
            format!("timestamp negativo inválido: {val}"),
        ))
    })
}

// SAFETY: `buf` must be a live JVM direct `ByteBuffer` whose underlying memory stays pinned
// and is not concurrently mutated for the duration of the synchronous JNI native call `'a`.
#[allow(unsafe_code)]
unsafe fn borrow_direct_buffer<'a>(
    env: &Env<'_>,
    buf: &JByteBuffer<'_>,
    offset: jint,
    len: jint,
    required: bool,
    field: &str,
) -> Result<&'a [u8], JniBridgeError> {
    let offset_usize = to_usize(offset, &format!("{field}.position"))?;
    let len_usize = to_usize(len, &format!("{field}.remaining"))?;

    if buf.is_null() {
        if required {
            return Err(JniBridgeError(FfiError::new(
                ErrorCode::InvalidFrame,
                format!("ByteBuffer obrigatório nulo em `{field}`"),
            )));
        }
        return Ok(&[]);
    }

    let ptr = env.get_direct_buffer_address(buf).map_err(|_| {
        JniBridgeError(FfiError::new(
            ErrorCode::InvalidFrame,
            format!("`{field}` deve ser ByteBuffer direto (allocateDirect)"),
        ))
    })?;
    let cap = env.get_direct_buffer_capacity(buf).map_err(|_| {
        JniBridgeError(FfiError::new(
            ErrorCode::InvalidFrame,
            format!("capacidade indisponível em `{field}`"),
        ))
    })?;

    let end = offset_usize.checked_add(len_usize).ok_or_else(|| {
        JniBridgeError(FfiError::new(
            ErrorCode::InvalidFrame,
            format!("overflow na janela [position, limit) de `{field}`"),
        ))
    })?;
    if end > cap {
        return Err(JniBridgeError(FfiError::new(
            ErrorCode::InvalidFrame,
            format!("janela [{offset_usize}, {end}) excede capacidade {cap} de `{field}`"),
        )));
    }
    if len_usize == 0 {
        return Ok(&[]);
    }
    if ptr.is_null() {
        return Err(JniBridgeError(FfiError::new(
            ErrorCode::InvalidFrame,
            format!("endereço direto nulo em `{field}`"),
        )));
    }

    // SAFETY: `ptr` is non-null from JNI `GetDirectBufferAddress` with `cap` valid bytes during
    // this synchronous call, and `end <= cap` was verified above before slicing `[offset_usize..end]`.
    let full = unsafe { slice::from_raw_parts(ptr.cast_const(), cap) };
    full.get(offset_usize..end).ok_or_else(|| {
        JniBridgeError(FfiError::new(
            ErrorCode::InvalidFrame,
            format!("janela fora dos limites de `{field}`"),
        ))
    })
}

fn build_outcome_object<'local>(
    env: &mut Env<'local>,
    outcome: &FrameAnalysisOutcome,
) -> Result<JObject<'local>, JniBridgeError> {
    let emb_obj: JObject<'local> = match &outcome.embedding {
        Some(emb) => {
            let arr = env.new_float_array(emb.len())?;
            arr.set_region(env, 0, emb)?;
            JObject::from(arr)
        }
        None => JObject::null(),
    };

    let uw = i32::try_from(outcome.upright_width).unwrap_or(i32::MAX);
    let uh = i32::try_from(outcome.upright_height).unwrap_or(i32::MAX);
    let tlen = i32::try_from(outcome.tensor_len).unwrap_or(i32::MAX);
    let tdig = i64::from_ne_bytes(outcome.tensor_digest_fnv1a.to_ne_bytes());
    let faces = i32::try_from(outcome.faces_detected).unwrap_or(i32::MAX);
    let edig = i64::from_ne_bytes(outcome.embedding_digest_fnv1a.to_ne_bytes());

    let obj = env.new_object(
        jni_str!("com/vultus/sdk/NativeFrameOutcome"),
        jni_sig!("(IIIJIFFFFF[FJ)V"),
        &[
            JValue::Int(uw),
            JValue::Int(uh),
            JValue::Int(tlen),
            JValue::Long(tdig),
            JValue::Int(faces),
            JValue::Float(outcome.top_bbox_x),
            JValue::Float(outcome.top_bbox_y),
            JValue::Float(outcome.top_bbox_w),
            JValue::Float(outcome.top_bbox_h),
            JValue::Float(outcome.top_confidence),
            JValue::Object(&emb_obj),
            JValue::Long(edig),
        ],
    )?;
    Ok(obj)
}

fn lookup_engine(handle: jlong) -> Result<Arc<VultusEngine>, JniBridgeError> {
    if handle <= 0 {
        return Err(JniBridgeError(FfiError::new(
            ErrorCode::InferenceFailed,
            "handle de engine inválido",
        )));
    }
    let guard = registry().lock().map_err(|_| {
        JniBridgeError(FfiError::new(
            ErrorCode::InferenceFailed,
            "falha de bloqueio no registro de engines",
        ))
    })?;
    guard.get(&handle).cloned().ok_or_else(|| {
        JniBridgeError(FfiError::new(
            ErrorCode::InferenceFailed,
            "handle de engine inexistente ou já destruído",
        ))
    })
}

/// Returns the core version string (`com.vultus.sdk.VultusNative.nativeVersion`).
#[allow(unsafe_code)]
#[unsafe(no_mangle)]
pub extern "system" fn Java_com_vultus_sdk_VultusNative_nativeVersion<'local>(
    mut unowned_env: EnvUnowned<'local>,
    _class: JClass<'local>,
) -> JString<'local> {
    unowned_env
        .with_env(|env| -> Result<JString<'local>, JniBridgeError> {
            Ok(JString::from_str(env, vultus_core::version())?)
        })
        .resolve::<VultusErrorPolicy>()
}

fn register_engine(engine: VultusEngine) -> Result<jlong, JniBridgeError> {
    let handle = NEXT_HANDLE.fetch_add(1, Ordering::Relaxed);
    let mut guard = registry().lock().map_err(|_| {
        JniBridgeError(FfiError::new(
            ErrorCode::InferenceFailed,
            "falha de bloqueio no registro de engines",
        ))
    })?;
    guard.insert(handle, Arc::new(engine));
    Ok(handle)
}

/// Creates and SHA-256-verifies a native inference engine (`com.vultus.sdk.VultusNative.nativeCreateEngine`).
#[allow(unsafe_code)]
#[unsafe(no_mangle)]
pub extern "system" fn Java_com_vultus_sdk_VultusNative_nativeCreateEngine<'local>(
    mut unowned_env: EnvUnowned<'local>,
    _class: JClass<'local>,
    bf_path: JString<'local>,
    bf_sha256_hex: JString<'local>,
    sf_path: JString<'local>,
    sf_sha256_hex: JString<'local>,
) -> jlong {
    unowned_env
        .with_env(|env| -> Result<jlong, JniBridgeError> {
            let bf_p = jstring_to_rust(env, &bf_path, "bfPath")?;
            let bf_s = jstring_to_rust(env, &bf_sha256_hex, "bfSha256Hex")?;
            let sf_p = jstring_to_rust(env, &sf_path, "sfPath")?;
            let sf_s = jstring_to_rust(env, &sf_sha256_hex, "sfSha256Hex")?;

            let engine = VultusEngine::load(Path::new(&bf_p), &bf_s, Path::new(&sf_p), &sf_s)?;
            register_engine(engine)
        })
        .resolve::<VultusErrorPolicy>()
}

/// Creates and SHA-256-verifies a detector-only native inference engine
/// (`com.vultus.sdk.VultusNative.nativeCreateDetectorEngine`).
#[allow(unsafe_code)]
#[unsafe(no_mangle)]
pub extern "system" fn Java_com_vultus_sdk_VultusNative_nativeCreateDetectorEngine<'local>(
    mut unowned_env: EnvUnowned<'local>,
    _class: JClass<'local>,
    bf_path: JString<'local>,
    bf_sha256_hex: JString<'local>,
) -> jlong {
    unowned_env
        .with_env(|env| -> Result<jlong, JniBridgeError> {
            let bf_p = jstring_to_rust(env, &bf_path, "bfPath")?;
            let bf_s = jstring_to_rust(env, &bf_sha256_hex, "bfSha256Hex")?;

            let engine = VultusEngine::load_detector(Path::new(&bf_p), &bf_s)?;
            register_engine(engine)
        })
        .resolve::<VultusErrorPolicy>()
}

/// Releases an engine handle (`com.vultus.sdk.VultusNative.nativeDestroyEngine`).
#[allow(unsafe_code)]
#[unsafe(no_mangle)]
pub extern "system" fn Java_com_vultus_sdk_VultusNative_nativeDestroyEngine<'local>(
    mut unowned_env: EnvUnowned<'local>,
    _class: JClass<'local>,
    handle: jlong,
) {
    unowned_env
        .with_env(|_env| -> Result<(), JniBridgeError> {
            if handle > 0
                && let Ok(mut guard) = registry().lock()
            {
                let _ = guard.remove(&handle);
            }
            Ok(())
        })
        .resolve::<VultusErrorPolicy>();
}

/// Preprocesses the `[position, limit)` window of direct `ByteBuffer` planes without copying
/// (`com.vultus.sdk.VultusNative.nativePreprocessDirect`).
#[allow(unsafe_code)]
#[unsafe(no_mangle)]
#[allow(clippy::too_many_arguments)]
pub extern "system" fn Java_com_vultus_sdk_VultusNative_nativePreprocessDirect<'local>(
    mut unowned_env: EnvUnowned<'local>,
    _class: JClass<'local>,
    width: jint,
    height: jint,
    pixel_format: jint,
    yuv_range: jint,
    rotation_degrees: jint,
    mirrored: jboolean,
    timestamp_ns: jlong,
    y_buf: JByteBuffer<'local>,
    y_offset: jint,
    y_len: jint,
    y_stride: jint,
    u_buf: JByteBuffer<'local>,
    u_offset: jint,
    u_len: jint,
    u_stride: jint,
    u_pixel_stride: jint,
    v_buf: JByteBuffer<'local>,
    v_offset: jint,
    v_len: jint,
    v_stride: jint,
    v_pixel_stride: jint,
) -> JObject<'local> {
    unowned_env
        .with_env(|env| -> Result<JObject<'local>, JniBridgeError> {
            // SAFETY: JVM direct ByteBuffer memory stays pinned and unmutated during this JNI call.
            let y_plane =
                unsafe { borrow_direct_buffer(env, &y_buf, y_offset, y_len, true, "yBuffer") }?;
            // SAFETY: direct ByteBuffer pinned and unmutated for this call.
            let u_plane =
                unsafe { borrow_direct_buffer(env, &u_buf, u_offset, u_len, false, "uBuffer") }?;
            // SAFETY: direct ByteBuffer pinned and unmutated for this call.
            let v_plane =
                unsafe { borrow_direct_buffer(env, &v_buf, v_offset, v_len, false, "vBuffer") }?;

            let input = FrameInput {
                width: to_u32(width, "width")?,
                height: to_u32(height, "height")?,
                pixel_format: to_u32(pixel_format, "pixelFormat")?,
                yuv_range: to_u32(yuv_range, "yuvRange")?,
                rotation_degrees: to_u16(rotation_degrees, "rotationDegrees")?,
                mirrored,
                timestamp_ns: to_u64_ts(timestamp_ns)?,
                y_plane,
                y_stride: to_usize(y_stride, "yStride")?,
                u_plane,
                u_stride: to_usize(u_stride, "uStride")?,
                u_pixel_stride: to_usize(u_pixel_stride, "uPixelStride")?,
                v_plane,
                v_stride: to_usize(v_stride, "vStride")?,
                v_pixel_stride: to_usize(v_pixel_stride, "vPixelStride")?,
            };

            let frame = build_frame_ref(&input)?;
            let outcome = preprocess_frame_only(&frame)?;
            build_outcome_object(env, &outcome)
        })
        .resolve::<VultusErrorPolicy>()
}

/// Preprocesses a frame from JVM `byte[]` planes (`com.vultus.sdk.VultusNative.nativePreprocessBytes`).
#[allow(unsafe_code)]
#[unsafe(no_mangle)]
#[allow(clippy::too_many_arguments)]
pub extern "system" fn Java_com_vultus_sdk_VultusNative_nativePreprocessBytes<'local>(
    mut unowned_env: EnvUnowned<'local>,
    _class: JClass<'local>,
    width: jint,
    height: jint,
    pixel_format: jint,
    yuv_range: jint,
    rotation_degrees: jint,
    mirrored: jboolean,
    timestamp_ns: jlong,
    y_arr: JByteArray<'local>,
    y_stride: jint,
    u_arr: JByteArray<'local>,
    u_stride: jint,
    u_pixel_stride: jint,
    v_arr: JByteArray<'local>,
    v_stride: jint,
    v_pixel_stride: jint,
) -> JObject<'local> {
    unowned_env
        .with_env(|env| -> Result<JObject<'local>, JniBridgeError> {
            let y_plane = if y_arr.is_null() {
                return Err(JniBridgeError(FfiError::new(
                    ErrorCode::InvalidFrame,
                    "array `yBytes` não pode ser nulo",
                )));
            } else {
                env.convert_byte_array(&y_arr)?
            };
            let u_plane = if u_arr.is_null() {
                Vec::new()
            } else {
                env.convert_byte_array(&u_arr)?
            };
            let v_plane = if v_arr.is_null() {
                Vec::new()
            } else {
                env.convert_byte_array(&v_arr)?
            };

            let input = FrameInput {
                width: to_u32(width, "width")?,
                height: to_u32(height, "height")?,
                pixel_format: to_u32(pixel_format, "pixelFormat")?,
                yuv_range: to_u32(yuv_range, "yuvRange")?,
                rotation_degrees: to_u16(rotation_degrees, "rotationDegrees")?,
                mirrored,
                timestamp_ns: to_u64_ts(timestamp_ns)?,
                y_plane: &y_plane,
                y_stride: to_usize(y_stride, "yStride")?,
                u_plane: &u_plane,
                u_stride: to_usize(u_stride, "uStride")?,
                u_pixel_stride: to_usize(u_pixel_stride, "uPixelStride")?,
                v_plane: &v_plane,
                v_stride: to_usize(v_stride, "vStride")?,
                v_pixel_stride: to_usize(v_pixel_stride, "vPixelStride")?,
            };

            let frame = build_frame_ref(&input)?;
            let outcome = preprocess_frame_only(&frame)?;
            build_outcome_object(env, &outcome)
        })
        .resolve::<VultusErrorPolicy>()
}

/// Runs the full T07 `tract` pipeline on zero-copy `[position, limit)` windows of direct `ByteBuffer`
/// planes (`com.vultus.sdk.VultusNative.nativeAnalyzeDirect`).
#[allow(unsafe_code)]
#[unsafe(no_mangle)]
#[allow(clippy::too_many_arguments)]
pub extern "system" fn Java_com_vultus_sdk_VultusNative_nativeAnalyzeDirect<'local>(
    mut unowned_env: EnvUnowned<'local>,
    _class: JClass<'local>,
    handle: jlong,
    width: jint,
    height: jint,
    pixel_format: jint,
    yuv_range: jint,
    rotation_degrees: jint,
    mirrored: jboolean,
    timestamp_ns: jlong,
    y_buf: JByteBuffer<'local>,
    y_offset: jint,
    y_len: jint,
    y_stride: jint,
    u_buf: JByteBuffer<'local>,
    u_offset: jint,
    u_len: jint,
    u_stride: jint,
    u_pixel_stride: jint,
    v_buf: JByteBuffer<'local>,
    v_offset: jint,
    v_len: jint,
    v_stride: jint,
    v_pixel_stride: jint,
) -> JObject<'local> {
    unowned_env
        .with_env(|env| -> Result<JObject<'local>, JniBridgeError> {
            let engine = lookup_engine(handle)?;
            // SAFETY: JVM direct ByteBuffer memory stays pinned and unmutated during this JNI call.
            let y_plane =
                unsafe { borrow_direct_buffer(env, &y_buf, y_offset, y_len, true, "yBuffer") }?;
            // SAFETY: direct ByteBuffer pinned and unmutated for this call.
            let u_plane =
                unsafe { borrow_direct_buffer(env, &u_buf, u_offset, u_len, false, "uBuffer") }?;
            // SAFETY: direct ByteBuffer pinned and unmutated for this call.
            let v_plane =
                unsafe { borrow_direct_buffer(env, &v_buf, v_offset, v_len, false, "vBuffer") }?;

            let input = FrameInput {
                width: to_u32(width, "width")?,
                height: to_u32(height, "height")?,
                pixel_format: to_u32(pixel_format, "pixelFormat")?,
                yuv_range: to_u32(yuv_range, "yuvRange")?,
                rotation_degrees: to_u16(rotation_degrees, "rotationDegrees")?,
                mirrored,
                timestamp_ns: to_u64_ts(timestamp_ns)?,
                y_plane,
                y_stride: to_usize(y_stride, "yStride")?,
                u_plane,
                u_stride: to_usize(u_stride, "uStride")?,
                u_pixel_stride: to_usize(u_pixel_stride, "uPixelStride")?,
                v_plane,
                v_stride: to_usize(v_stride, "vStride")?,
                v_pixel_stride: to_usize(v_pixel_stride, "vPixelStride")?,
            };

            let frame = build_frame_ref(&input)?;
            let outcome = engine.analyze_frame(&frame)?;
            build_outcome_object(env, &outcome)
        })
        .resolve::<VultusErrorPolicy>()
}

/// Runs the full T07 `tract` pipeline on JVM `byte[]` planes
/// (`com.vultus.sdk.VultusNative.nativeAnalyzeBytes`).
#[allow(unsafe_code)]
#[unsafe(no_mangle)]
#[allow(clippy::too_many_arguments)]
pub extern "system" fn Java_com_vultus_sdk_VultusNative_nativeAnalyzeBytes<'local>(
    mut unowned_env: EnvUnowned<'local>,
    _class: JClass<'local>,
    handle: jlong,
    width: jint,
    height: jint,
    pixel_format: jint,
    yuv_range: jint,
    rotation_degrees: jint,
    mirrored: jboolean,
    timestamp_ns: jlong,
    y_arr: JByteArray<'local>,
    y_stride: jint,
    u_arr: JByteArray<'local>,
    u_stride: jint,
    u_pixel_stride: jint,
    v_arr: JByteArray<'local>,
    v_stride: jint,
    v_pixel_stride: jint,
) -> JObject<'local> {
    unowned_env
        .with_env(|env| -> Result<JObject<'local>, JniBridgeError> {
            let engine = lookup_engine(handle)?;
            let y_plane = if y_arr.is_null() {
                return Err(JniBridgeError(FfiError::new(
                    ErrorCode::InvalidFrame,
                    "array `yBytes` não pode ser nulo",
                )));
            } else {
                env.convert_byte_array(&y_arr)?
            };
            let u_plane = if u_arr.is_null() {
                Vec::new()
            } else {
                env.convert_byte_array(&u_arr)?
            };
            let v_plane = if v_arr.is_null() {
                Vec::new()
            } else {
                env.convert_byte_array(&v_arr)?
            };

            let input = FrameInput {
                width: to_u32(width, "width")?,
                height: to_u32(height, "height")?,
                pixel_format: to_u32(pixel_format, "pixelFormat")?,
                yuv_range: to_u32(yuv_range, "yuvRange")?,
                rotation_degrees: to_u16(rotation_degrees, "rotationDegrees")?,
                mirrored,
                timestamp_ns: to_u64_ts(timestamp_ns)?,
                y_plane: &y_plane,
                y_stride: to_usize(y_stride, "yStride")?,
                u_plane: &u_plane,
                u_stride: to_usize(u_stride, "uStride")?,
                u_pixel_stride: to_usize(u_pixel_stride, "uPixelStride")?,
                v_plane: &v_plane,
                v_stride: to_usize(v_stride, "vStride")?,
                v_pixel_stride: to_usize(v_pixel_stride, "vPixelStride")?,
            };

            let frame = build_frame_ref(&input)?;
            let outcome = engine.analyze_frame(&frame)?;
            build_outcome_object(env, &outcome)
        })
        .resolve::<VultusErrorPolicy>()
}

fn read_issue_codes(env: &Env<'_>, arr: &JIntArray<'_>) -> Result<Vec<i32>, JniBridgeError> {
    if arr.is_null() {
        return Ok(Vec::new());
    }
    let len = arr.len(env)?;
    if len > auto_capture_bridge::MAX_ISSUES_PER_CALL {
        return Err(JniBridgeError(FfiError::new(
            ErrorCode::InvalidSignalValue,
            "array de issues excede o limite",
        )));
    }
    let mut codes = vec![0_i32; len];
    arr.get_region(env, 0, &mut codes)?;
    Ok(codes)
}

fn to_long_array<'local>(
    env: &mut Env<'local>,
    values: &[i64],
) -> Result<JLongArray<'local>, JniBridgeError> {
    let arr = env.new_long_array(values.len())?;
    arr.set_region(env, 0, values)?;
    Ok(arr)
}

/// Opens a T15 automatic capture session (`com.vultus.sdk.VultusNative.nativeAutoCaptureCreate`).
#[allow(unsafe_code)]
#[unsafe(no_mangle)]
pub extern "system" fn Java_com_vultus_sdk_VultusNative_nativeAutoCaptureCreate<'local>(
    mut unowned_env: EnvUnowned<'local>,
    _class: JClass<'local>,
    max_attempts: jint,
    session_timeout_ms: jlong,
    min_quality_score: jfloat,
    started_at_ns: jlong,
) -> jlong {
    unowned_env
        .with_env(|_env| -> Result<jlong, JniBridgeError> {
            Ok(auto_capture_bridge::create(
                max_attempts,
                session_timeout_ms,
                min_quality_score,
                started_at_ns,
            )?)
        })
        .resolve::<VultusErrorPolicy>()
}

/// Feeds one typed observation (`com.vultus.sdk.VultusNative.nativeAutoCaptureObserve`).
#[allow(unsafe_code)]
#[unsafe(no_mangle)]
pub extern "system" fn Java_com_vultus_sdk_VultusNative_nativeAutoCaptureObserve<'local>(
    mut unowned_env: EnvUnowned<'local>,
    _class: JClass<'local>,
    handle: jlong,
    kind: jint,
    score: jfloat,
    issues: JIntArray<'local>,
    now_ns: jlong,
) -> JLongArray<'local> {
    unowned_env
        .with_env(|env| -> Result<JLongArray<'local>, JniBridgeError> {
            let codes = read_issue_codes(env, &issues)?;
            let encoded = auto_capture_bridge::observe(handle, kind, score, &codes, now_ns)?;
            to_long_array(env, &encoded)
        })
        .resolve::<VultusErrorPolicy>()
}

/// Advances the clock without a frame (`com.vultus.sdk.VultusNative.nativeAutoCaptureAdvanceTime`).
#[allow(unsafe_code)]
#[unsafe(no_mangle)]
pub extern "system" fn Java_com_vultus_sdk_VultusNative_nativeAutoCaptureAdvanceTime<'local>(
    mut unowned_env: EnvUnowned<'local>,
    _class: JClass<'local>,
    handle: jlong,
    now_ns: jlong,
) -> JLongArray<'local> {
    unowned_env
        .with_env(|env| -> Result<JLongArray<'local>, JniBridgeError> {
            let encoded = auto_capture_bridge::advance_time(handle, now_ns)?;
            to_long_array(env, &encoded)
        })
        .resolve::<VultusErrorPolicy>()
}

/// Reports successful processing of a selection
/// (`com.vultus.sdk.VultusNative.nativeAutoCaptureCompleteProcessing`).
#[allow(unsafe_code)]
#[unsafe(no_mangle)]
pub extern "system" fn Java_com_vultus_sdk_VultusNative_nativeAutoCaptureCompleteProcessing<
    'local,
>(
    mut unowned_env: EnvUnowned<'local>,
    _class: JClass<'local>,
    handle: jlong,
    token: jlong,
    now_ns: jlong,
) -> JLongArray<'local> {
    unowned_env
        .with_env(|env| -> Result<JLongArray<'local>, JniBridgeError> {
            let encoded = auto_capture_bridge::complete_processing(handle, token, now_ns)?;
            to_long_array(env, &encoded)
        })
        .resolve::<VultusErrorPolicy>()
}

/// Reports failed processing of a selection
/// (`com.vultus.sdk.VultusNative.nativeAutoCaptureRecordProcessingFailure`).
#[allow(unsafe_code)]
#[unsafe(no_mangle)]
pub extern "system" fn Java_com_vultus_sdk_VultusNative_nativeAutoCaptureRecordProcessingFailure<
    'local,
>(
    mut unowned_env: EnvUnowned<'local>,
    _class: JClass<'local>,
    handle: jlong,
    token: jlong,
    issues: JIntArray<'local>,
    now_ns: jlong,
) -> JLongArray<'local> {
    unowned_env
        .with_env(|env| -> Result<JLongArray<'local>, JniBridgeError> {
            let codes = read_issue_codes(env, &issues)?;
            let encoded =
                auto_capture_bridge::record_processing_failure(handle, token, &codes, now_ns)?;
            to_long_array(env, &encoded)
        })
        .resolve::<VultusErrorPolicy>()
}

/// Reads the current state and attempt counters (`com.vultus.sdk.VultusNative.nativeAutoCaptureState`).
#[allow(unsafe_code)]
#[unsafe(no_mangle)]
pub extern "system" fn Java_com_vultus_sdk_VultusNative_nativeAutoCaptureState<'local>(
    mut unowned_env: EnvUnowned<'local>,
    _class: JClass<'local>,
    handle: jlong,
) -> JLongArray<'local> {
    unowned_env
        .with_env(|env| -> Result<JLongArray<'local>, JniBridgeError> {
            let encoded = auto_capture_bridge::state(handle)?;
            to_long_array(env, &encoded)
        })
        .resolve::<VultusErrorPolicy>()
}

/// Closes a session idempotently (`com.vultus.sdk.VultusNative.nativeAutoCaptureClose`).
#[allow(unsafe_code)]
#[unsafe(no_mangle)]
pub extern "system" fn Java_com_vultus_sdk_VultusNative_nativeAutoCaptureClose<'local>(
    mut unowned_env: EnvUnowned<'local>,
    _class: JClass<'local>,
    handle: jlong,
) {
    unowned_env
        .with_env(|_env| -> Result<(), JniBridgeError> {
            auto_capture_bridge::close(handle);
            Ok(())
        })
        .resolve::<VultusErrorPolicy>();
}

/// Diagnostic counters `[open sessions, retained tokens]` for leak tests
/// (`com.vultus.sdk.VultusNative.nativeAutoCaptureLiveCounts`).
#[allow(unsafe_code)]
#[unsafe(no_mangle)]
pub extern "system" fn Java_com_vultus_sdk_VultusNative_nativeAutoCaptureLiveCounts<'local>(
    mut unowned_env: EnvUnowned<'local>,
    _class: JClass<'local>,
) -> JLongArray<'local> {
    unowned_env
        .with_env(|env| -> Result<JLongArray<'local>, JniBridgeError> {
            let sessions =
                i64::try_from(auto_capture_bridge::live_session_count()).unwrap_or(i64::MAX);
            let tokens = i64::try_from(auto_capture_bridge::live_token_count()).unwrap_or(i64::MAX);
            to_long_array(env, &[sessions, tokens])
        })
        .resolve::<VultusErrorPolicy>()
}
