//! Host UniFFI prototype calling the exact same T07 pipeline (`vultus-core` + `vultus-infer` `rt-tract`).

#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing,
    clippy::print_stdout,
    clippy::print_stderr
)]

use std::fmt;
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

uniffi::setup_scaffolding!();

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum UniffiPixelFormat {
    Nv21,
    Nv12,
    I420,
    Yuv420888,
    Rgb8,
    Bgra8,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum UniffiYuvRange {
    Full,
    Limited,
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct UniffiFrameInput {
    pub width: u32,
    pub height: u32,
    pub pixel_format: UniffiPixelFormat,
    pub yuv_range: UniffiYuvRange,
    pub rotation_degrees: u16,
    pub mirrored: bool,
    pub timestamp_ns: u64,
    pub y_plane: Vec<u8>,
    pub y_stride: u64,
    pub u_plane: Vec<u8>,
    pub u_stride: u64,
    pub u_pixel_stride: u64,
    pub v_plane: Vec<u8>,
    pub v_stride: u64,
    pub v_pixel_stride: u64,
}

#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct UniffiFrameResult {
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

#[derive(Debug, Clone, uniffi::Error)]
pub enum UniffiProtoError {
    VultusError {
        numeric_code: u32,
        code_str: String,
        message: String,
        actionable_hint: Option<String>,
    },
}

impl fmt::Display for UniffiProtoError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::VultusError {
                numeric_code,
                code_str,
                message,
                ..
            } => write!(f, "{code_str} ({numeric_code}): {message}"),
        }
    }
}

impl std::error::Error for UniffiProtoError {}

impl From<Error> for UniffiProtoError {
    fn from(err: Error) -> Self {
        let code = err.code();
        Self::VultusError {
            numeric_code: code.numeric_code(),
            code_str: code.as_str().to_owned(),
            message: err.message().to_owned(),
            actionable_hint: code.actionable_hint().map(str::to_owned),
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

fn parse_sha256_hex(hex: &str) -> Result<[u8; 32], UniffiProtoError> {
    let trimmed = hex.trim();
    if trimmed.len() != 64 {
        return Err(UniffiProtoError::from(Error::new(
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
            return Err(UniffiProtoError::from(Error::new(
                ErrorCode::InferenceFailed,
                "SHA-256 inválido",
            )));
        };
        let hi = hex_nibble(hi_b).ok_or_else(|| {
            UniffiProtoError::from(Error::new(
                ErrorCode::InferenceFailed,
                "caractere hexadecimal inválido no SHA-256",
            ))
        })?;
        let lo = hex_nibble(lo_b).ok_or_else(|| {
            UniffiProtoError::from(Error::new(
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

fn to_usize(v: u64, field: &str) -> Result<usize, UniffiProtoError> {
    usize::try_from(v).map_err(|_| {
        UniffiProtoError::from(Error::new(
            ErrorCode::InvalidFrame,
            format!("overflow em `{field}`"),
        ))
    })
}

fn build_frame_ref(input: &UniffiFrameInput) -> Result<FrameRef<'_>, UniffiProtoError> {
    let format = match input.pixel_format {
        UniffiPixelFormat::Nv21 => PixelFormat::Nv21,
        UniffiPixelFormat::Nv12 => PixelFormat::Nv12,
        UniffiPixelFormat::I420 => PixelFormat::I420,
        UniffiPixelFormat::Yuv420888 => PixelFormat::Yuv420888,
        UniffiPixelFormat::Rgb8 => PixelFormat::Rgb8,
        UniffiPixelFormat::Bgra8 => PixelFormat::Bgra8,
    };
    let range = match input.yuv_range {
        UniffiYuvRange::Full => YuvRange::Full,
        UniffiYuvRange::Limited => YuvRange::Limited,
    };
    let rotation =
        Rotation::from_degrees(input.rotation_degrees).map_err(UniffiProtoError::from)?;

    let y_stride = to_usize(input.y_stride, "y_stride")?;
    let u_stride = to_usize(input.u_stride, "u_stride")?;
    let u_pixel_stride = to_usize(input.u_pixel_stride, "u_pixel_stride")?;
    let v_stride = to_usize(input.v_stride, "v_stride")?;
    let v_pixel_stride = to_usize(input.v_pixel_stride, "v_pixel_stride")?;

    let planes = match format {
        PixelFormat::Rgb8 | PixelFormat::Bgra8 => FramePlanes::Packed {
            data: &input.y_plane,
            row_stride: y_stride,
        },
        PixelFormat::Nv21 | PixelFormat::Nv12 => FramePlanes::SemiPlanar {
            y: &input.y_plane,
            y_stride,
            uv: &input.u_plane,
            uv_stride: u_stride,
        },
        PixelFormat::I420 => FramePlanes::Planar {
            y: &input.y_plane,
            y_stride,
            u: &input.u_plane,
            u_stride,
            v: &input.v_plane,
            v_stride,
        },
        PixelFormat::Yuv420888 => FramePlanes::Yuv420 {
            y: &input.y_plane,
            y_stride,
            u: &input.u_plane,
            u_stride,
            u_pixel_stride,
            v: &input.v_plane,
            v_stride,
            v_pixel_stride,
        },
        _ => {
            return Err(UniffiProtoError::from(Error::new(
                ErrorCode::InvalidFrame,
                "formato de pixel não suportado",
            )));
        }
    };

    let frame = FrameRef::from_planes(
        input.width,
        input.height,
        format,
        planes,
        rotation,
        input.timestamp_ns,
    )
    .map_err(UniffiProtoError::from)?
    .with_orientation(FrameOrientation::new(rotation, input.mirrored))
    .with_yuv_range(range);

    Ok(frame)
}

#[uniffi::export]
pub fn uniffi_preprocess_frame(
    input: UniffiFrameInput,
) -> Result<UniffiFrameResult, UniffiProtoError> {
    let frame = build_frame_ref(&input)?;
    let model_id = ModelId::new("blazeface-short-range", "v1").map_err(UniffiProtoError::from)?;
    let mut scratch = FrameScratch::new();
    let _tf = preprocess_letterbox_nchw_into(
        &frame,
        BLAZEFACE_INPUT_SIZE,
        BLAZEFACE_INPUT_SIZE,
        ChannelOrder::Rgb,
        Normalization::MinusOneToOne,
        &model_id,
        &mut scratch.detector_nchw,
    )
    .map_err(|e| UniffiProtoError::from(Error::from(e)))?;

    let (uw, uh) = frame.upright_dimensions();
    let tensor_len = u32::try_from(scratch.detector_nchw.len()).unwrap_or(u32::MAX);
    let tensor_digest = fnv1a_f32_slice(&scratch.detector_nchw);

    Ok(UniffiFrameResult {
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

#[derive(uniffi::Object)]
pub struct UniffiProtoEngine {
    detector: TractBlazeFaceDetector,
    embedder: TractSfaceEmbedder,
}

#[uniffi::export]
impl UniffiProtoEngine {
    #[uniffi::constructor]
    pub fn load(
        bf_path: String,
        bf_sha256_hex: String,
        sf_path: String,
        sf_sha256_hex: String,
    ) -> Result<Self, UniffiProtoError> {
        let bf_sha = parse_sha256_hex(&bf_sha256_hex)?;
        let sf_sha = parse_sha256_hex(&sf_sha256_hex)?;

        let bf_id = ModelId::new("blazeface-short-range", "v1").map_err(UniffiProtoError::from)?;
        let bf_desc = ModelDescriptor::new(
            bf_id,
            ModelTask::FaceDetection,
            bf_sha,
            BLAZEFACE_INPUT_SIZE,
            BLAZEFACE_INPUT_SIZE,
        )
        .map_err(UniffiProtoError::from)?;

        let sf_id = ModelId::new("sface-2021dec", "2021dec").map_err(UniffiProtoError::from)?;
        let sf_desc = ModelDescriptor::new(
            sf_id,
            ModelTask::FaceEmbedding,
            sf_sha,
            SFACE_INPUT_SIZE,
            SFACE_INPUT_SIZE,
        )
        .map_err(UniffiProtoError::from)?;

        let detector =
            TractBlazeFaceDetector::load(Path::new(&bf_path), bf_desc, ThreadConfig::SingleThread)
                .map_err(|e| UniffiProtoError::from(Error::from(e)))?;
        let embedder =
            TractSfaceEmbedder::load(Path::new(&sf_path), sf_desc, ThreadConfig::SingleThread)
                .map_err(|e| UniffiProtoError::from(Error::from(e)))?;

        Ok(Self { detector, embedder })
    }

    pub fn analyze_frame(
        &self,
        input: UniffiFrameInput,
    ) -> Result<UniffiFrameResult, UniffiProtoError> {
        let frame = build_frame_ref(&input)?;
        let mut frame_scratch = FrameScratch::new();
        let mut bf_scratch = BlazeFaceScratch::new();

        let _tf = preprocess_letterbox_nchw_into(
            &frame,
            BLAZEFACE_INPUT_SIZE,
            BLAZEFACE_INPUT_SIZE,
            ChannelOrder::Rgb,
            Normalization::MinusOneToOne,
            self.detector.descriptor().id(),
            &mut frame_scratch.detector_nchw,
        )
        .map_err(|e| UniffiProtoError::from(Error::from(e)))?;
        let tensor_len = u32::try_from(frame_scratch.detector_nchw.len()).unwrap_or(u32::MAX);
        let tensor_digest = fnv1a_f32_slice(&frame_scratch.detector_nchw);

        let faces = self
            .detector
            .detect_with_keypoints_with_scratch(&frame, &mut frame_scratch, &mut bf_scratch)
            .map_err(|e| UniffiProtoError::from(Error::from(e)))?;

        let (uw, uh) = frame.upright_dimensions();
        let faces_detected = u32::try_from(faces.len()).unwrap_or(u32::MAX);

        if let Some(top) = faces.first() {
            let emb = self
                .embedder
                .embed_with_keypoints_with_scratch(&frame, &top.keypoints, &mut frame_scratch)
                .map_err(|e| UniffiProtoError::from(Error::from(e)))?;
            let bbox = top.detection.bbox();
            Ok(UniffiFrameResult {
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
            Ok(UniffiFrameResult {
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
}
