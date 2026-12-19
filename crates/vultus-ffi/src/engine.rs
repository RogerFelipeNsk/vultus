//! Safe engine lifecycle and T07 `tract` pipeline execution without buffer retention
//! (`REQ-PLT-001`, `REQ-MOD-001`, `REQ-MOD-007`, `REQ-PRV-003`, `REQ-PRV-004`).

use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};

use vultus_core::error::ErrorCode;
use vultus_core::frame::FrameRef;
use vultus_core::model::{FaceDetector, ModelDescriptor, ModelId, ModelTask};
use vultus_infer::ThreadConfig;
#[cfg(not(target_os = "ios"))]
use vultus_infer::align::SFACE_INPUT_SIZE;
use vultus_infer::blazeface::{BLAZEFACE_INPUT_SIZE, BlazeFaceScratch};
use vultus_infer::preprocess::{ChannelOrder, Normalization, preprocess_letterbox_nchw_into};
use vultus_infer::tract_rt::TractBlazeFaceDetector;
#[cfg(not(target_os = "ios"))]
use vultus_infer::tract_rt::TractSfaceEmbedder;
use vultus_infer::yuv::FrameScratch;

use crate::error::FfiError;

static LIVE_ENGINES: AtomicUsize = AtomicUsize::new(0);

/// Returns the current number of live [`VultusEngine`] instances (diagnostic for native drop proofs).
#[doc(hidden)]
#[must_use]
pub fn live_engine_count() -> usize {
    LIVE_ENGINES.load(Ordering::Acquire)
}

/// Deterministic output produced by forwarding a frame through the T07 pipeline.
#[derive(Debug, Clone, PartialEq)]
pub struct FrameAnalysisOutcome {
    /// Frame width after applying orientation normalization.
    pub upright_width: u32,
    /// Frame height after applying orientation normalization.
    pub upright_height: u32,
    /// Preprocessed detector tensor length in floats (`3 * 128 * 128`).
    pub tensor_len: u32,
    /// FNV-1a 64-bit digest over the preprocessed tensor floats (for deterministic verification).
    pub tensor_digest_fnv1a: u64,
    /// Number of faces detected by `BlazeFace`.
    pub faces_detected: u32,
    /// Normalized bounding box `x` of the highest-confidence face (or `0.0`).
    pub top_bbox_x: f32,
    /// Normalized bounding box `y` of the highest-confidence face (or `0.0`).
    pub top_bbox_y: f32,
    /// Normalized bounding box `width` of the highest-confidence face (or `0.0`).
    pub top_bbox_w: f32,
    /// Normalized bounding box `height` of the highest-confidence face (or `0.0`).
    pub top_bbox_h: f32,
    /// Detection confidence score in `[0.0, 1.0]` (or `0.0`).
    pub top_confidence: f32,
    /// 128-D face embedding extracted for the top face, when at least one face is detected.
    pub embedding: Option<Vec<f32>>,
    /// FNV-1a 64-bit digest of `embedding` (or `0` when no face was detected).
    pub embedding_digest_fnv1a: u64,
}

/// Stateful inference engine backed by pure-Rust `tract-onnx` (`ADR-0011`).
///
/// Holds only immutable model execution plans; never retains caller frame buffers (`REQ-PRV-003`).
pub struct VultusEngine {
    detector: TractBlazeFaceDetector,
    #[cfg(not(target_os = "ios"))]
    embedder: Option<TractSfaceEmbedder>,
}

impl Drop for VultusEngine {
    fn drop(&mut self) {
        LIVE_ENGINES.fetch_sub(1, Ordering::Release);
    }
}

fn build_blazeface_descriptor(blazeface_sha256_hex: &str) -> Result<ModelDescriptor, FfiError> {
    let bf_sha = parse_sha256_hex(blazeface_sha256_hex)?;
    let bf_id = ModelId::new("blazeface-short-range", "v1").map_err(FfiError::from)?;
    ModelDescriptor::new(
        bf_id,
        ModelTask::FaceDetection,
        bf_sha,
        BLAZEFACE_INPUT_SIZE,
        BLAZEFACE_INPUT_SIZE,
    )
    .map_err(FfiError::from)
}

impl VultusEngine {
    /// Loads and SHA-256-verifies only the `BlazeFace` ONNX detector (`REQ-MOD-007`, `REQ-PLT-004`).
    ///
    /// Used by single-model targets (such as the iOS `PoC` spike) without loading `SFace`.
    ///
    /// # Errors
    ///
    /// Returns [`ErrorCode::InferenceFailed`] on missing file, invalid SHA-256 hex, digest
    /// mismatch, or model parse failure.
    pub fn load_detector(
        blazeface_path: &Path,
        blazeface_sha256_hex: &str,
    ) -> Result<Self, FfiError> {
        let bf_desc = build_blazeface_descriptor(blazeface_sha256_hex)?;
        let detector =
            TractBlazeFaceDetector::load(blazeface_path, bf_desc, ThreadConfig::SingleThread)
                .map_err(FfiError::from)?;
        LIVE_ENGINES.fetch_add(1, Ordering::AcqRel);
        Ok(Self {
            detector,
            #[cfg(not(target_os = "ios"))]
            embedder: None,
        })
    }

    /// Loads and SHA-256-verifies `BlazeFace` and `SFace` ONNX models (`REQ-MOD-007`).
    ///
    /// # Errors
    ///
    /// Returns [`ErrorCode::InferenceFailed`] on missing files, invalid SHA-256 hex, digest
    /// mismatch, or model parse failure.
    #[cfg(not(target_os = "ios"))]
    pub fn load(
        blazeface_path: &Path,
        blazeface_sha256_hex: &str,
        sface_path: &Path,
        sface_sha256_hex: &str,
    ) -> Result<Self, FfiError> {
        let bf_desc = build_blazeface_descriptor(blazeface_sha256_hex)?;
        let sf_sha = parse_sha256_hex(sface_sha256_hex)?;

        let sf_id = ModelId::new("sface-2021dec", "2021dec").map_err(FfiError::from)?;
        let sf_desc = ModelDescriptor::new(
            sf_id,
            ModelTask::FaceEmbedding,
            sf_sha,
            SFACE_INPUT_SIZE,
            SFACE_INPUT_SIZE,
        )
        .map_err(FfiError::from)?;

        let detector =
            TractBlazeFaceDetector::load(blazeface_path, bf_desc, ThreadConfig::SingleThread)
                .map_err(FfiError::from)?;
        let embedder = TractSfaceEmbedder::load(sface_path, sf_desc, ThreadConfig::SingleThread)
            .map_err(FfiError::from)?;

        LIVE_ENGINES.fetch_add(1, Ordering::AcqRel);
        Ok(Self {
            detector,
            embedder: Some(embedder),
        })
    }

    /// Runs T07 preprocessing, `BlazeFace` detection, and (if an embedder is loaded and a face is
    /// found) Umeyama alignment + `SFace` embedding extraction in `tract`.
    ///
    /// All intermediate scratch buffers are allocated locally and dropped before returning,
    /// guaranteeing zero frame/biometric retention across calls (`REQ-PRV-003`).
    ///
    /// # Errors
    ///
    /// Returns [`ErrorCode::InvalidFrame`] or [`ErrorCode::InferenceFailed`] if frame layout or
    /// model execution fails.
    pub fn analyze_frame(&self, frame: &FrameRef<'_>) -> Result<FrameAnalysisOutcome, FfiError> {
        let mut frame_scratch = FrameScratch::new();
        let mut bf_scratch = BlazeFaceScratch::new();

        let _tf = preprocess_letterbox_nchw_into(
            frame,
            BLAZEFACE_INPUT_SIZE,
            BLAZEFACE_INPUT_SIZE,
            ChannelOrder::Rgb,
            Normalization::MinusOneToOne,
            self.detector.descriptor().id(),
            &mut frame_scratch.detector_nchw,
        )
        .map_err(FfiError::from)?;

        let tensor_len = u32::try_from(frame_scratch.detector_nchw.len()).unwrap_or(u32::MAX);
        let tensor_digest_fnv1a = fnv1a_f32_slice(&frame_scratch.detector_nchw);

        let faces = self
            .detector
            .detect_with_keypoints_with_scratch(frame, &mut frame_scratch, &mut bf_scratch)
            .map_err(FfiError::from)?;

        let (upright_width, upright_height) = frame.upright_dimensions();
        let faces_detected = u32::try_from(faces.len()).unwrap_or(u32::MAX);

        if let Some(top) = faces.first() {
            let bbox = top.detection.bbox();
            #[cfg(not(target_os = "ios"))]
            let (embedding, embedding_digest_fnv1a) = if let Some(embedder) = &self.embedder {
                let emb = embedder
                    .embed_with_keypoints_with_scratch(frame, &top.keypoints, &mut frame_scratch)
                    .map_err(FfiError::from)?;
                let digest = fnv1a_f32_slice(&emb);
                (Some(emb), digest)
            } else {
                (None, 0)
            };
            #[cfg(target_os = "ios")]
            let (embedding, embedding_digest_fnv1a) = (None, 0);

            Ok(FrameAnalysisOutcome {
                upright_width,
                upright_height,
                tensor_len,
                tensor_digest_fnv1a,
                faces_detected,
                top_bbox_x: bbox.x(),
                top_bbox_y: bbox.y(),
                top_bbox_w: bbox.width(),
                top_bbox_h: bbox.height(),
                top_confidence: top.detection.confidence().value(),
                embedding,
                embedding_digest_fnv1a,
            })
        } else {
            Ok(FrameAnalysisOutcome {
                upright_width,
                upright_height,
                tensor_len,
                tensor_digest_fnv1a,
                faces_detected: 0,
                top_bbox_x: 0.0,
                top_bbox_y: 0.0,
                top_bbox_w: 0.0,
                top_bbox_h: 0.0,
                top_confidence: 0.0,
                embedding: None,
                embedding_digest_fnv1a: 0,
            })
        }
    }
}

/// Runs T07 frame validation, orientation normalization, and `128x128` letterbox preprocessing
/// without requiring loaded model weights (`REQ-CAP-002`, `REQ-PRF-003`).
///
/// # Errors
///
/// Returns [`ErrorCode::InvalidFrame`] or [`ErrorCode::InferenceFailed`] on invalid frame layout.
pub fn preprocess_frame_only(frame: &FrameRef<'_>) -> Result<FrameAnalysisOutcome, FfiError> {
    let model_id = ModelId::new("blazeface-short-range", "v1").map_err(FfiError::from)?;
    let mut frame_scratch = FrameScratch::new();
    let _tf = preprocess_letterbox_nchw_into(
        frame,
        BLAZEFACE_INPUT_SIZE,
        BLAZEFACE_INPUT_SIZE,
        ChannelOrder::Rgb,
        Normalization::MinusOneToOne,
        &model_id,
        &mut frame_scratch.detector_nchw,
    )
    .map_err(FfiError::from)?;

    let (upright_width, upright_height) = frame.upright_dimensions();
    let tensor_len = u32::try_from(frame_scratch.detector_nchw.len()).unwrap_or(u32::MAX);
    let tensor_digest_fnv1a = fnv1a_f32_slice(&frame_scratch.detector_nchw);

    Ok(FrameAnalysisOutcome {
        upright_width,
        upright_height,
        tensor_len,
        tensor_digest_fnv1a,
        faces_detected: 0,
        top_bbox_x: 0.0,
        top_bbox_y: 0.0,
        top_bbox_w: 0.0,
        top_bbox_h: 0.0,
        top_confidence: 0.0,
        embedding: None,
        embedding_digest_fnv1a: 0,
    })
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

fn parse_sha256_hex(hex: &str) -> Result<[u8; 32], FfiError> {
    let trimmed = hex.trim();
    if trimmed.len() != 64 {
        return Err(FfiError::new(
            ErrorCode::InferenceFailed,
            "SHA-256 esperado deve ter 64 caracteres hexadecimais",
        ));
    }
    let mut out = [0_u8; 32];
    let bytes = trimmed.as_bytes();
    for (i, slot) in out.iter_mut().enumerate() {
        let hi_idx = i * 2;
        let lo_idx = hi_idx + 1;
        let (Some(&hi_b), Some(&lo_b)) = (bytes.get(hi_idx), bytes.get(lo_idx)) else {
            return Err(FfiError::new(
                ErrorCode::InferenceFailed,
                "SHA-256 inválido",
            ));
        };
        let hi = hex_nibble(hi_b).ok_or_else(|| {
            FfiError::new(
                ErrorCode::InferenceFailed,
                "caractere hexadecimal inválido no SHA-256",
            )
        })?;
        let lo = hex_nibble(lo_b).ok_or_else(|| {
            FfiError::new(
                ErrorCode::InferenceFailed,
                "caractere hexadecimal inválido no SHA-256",
            )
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
