//! Pure-Rust Sonos `tract-onnx` implementations of [`FaceDetector`] and [`FaceEmbedder`].

use std::io::Cursor;
use std::path::Path;

use tract_onnx::prelude::*;
use vultus_core::frame::FrameRef;
use vultus_core::model::{
    FaceDetection, FaceDetector, FaceEmbedder, InferenceError, InferenceErrorKind, ModelDescriptor,
    ModelId, ModelTask, QualityAssessor,
};
use vultus_core::signals::{QualityAssessment, SignalOrigin};

use crate::ThreadConfig;
use crate::align::{
    SFACE_INPUT_SIZE, align_face_112x112, align_face_112x112_into,
    align_face_112x112_normalized_into,
};
use crate::blazeface::{
    Anchor, BLAZEFACE_INPUT_SIZE, BLAZEFACE_NUM_ANCHORS, BlazeFaceScratch, DEFAULT_IOU_THRESHOLD,
    DEFAULT_SCORE_THRESHOLD, DetectedFace, decode_and_nms_with_scratch,
    generate_short_range_anchors,
};
use crate::loader::verify_and_read_model;
use crate::preprocess::{
    ChannelOrder, Normalization, Point2f, preprocess_crop_nchw, preprocess_letterbox_nchw_into,
};
use crate::quality::{EDIFFIQA_INPUT_SIZE, interpret_ediffiqa_output};
use crate::yuv::FrameScratch;

type TractRunnable = std::sync::Arc<RunnableModel<TypedFact, Box<dyn TypedOp>>>;

fn load_tract_nchw_plan(
    model_path: &Path,
    descriptor: &ModelDescriptor,
    expected_task: ModelTask,
    expected_size: u32,
    model_label: &str,
) -> Result<TractRunnable, InferenceError> {
    let model_id = descriptor.id().clone();
    if descriptor.task() != expected_task
        || descriptor.input_dimensions() != (expected_size, expected_size)
    {
        return Err(InferenceError::new(
            InferenceErrorKind::InvalidInput,
            model_id,
            format!(
                "ModelDescriptor incompatível com {model_label} {expected_size}x{expected_size}"
            ),
        ));
    }

    let bytes = verify_and_read_model(model_path, descriptor)?;
    let size = usize::try_from(expected_size).unwrap_or(112);
    let mut cursor = Cursor::new(&bytes);
    let model = tract_onnx::onnx()
        .model_for_read(&mut cursor)
        .map_err(|e| {
            InferenceError::new(
                InferenceErrorKind::RuntimeFailure,
                model_id.clone(),
                format!("falha ao ler {model_label} no tract: {e}"),
            )
        })?;
    drop(bytes);

    model
        .with_input_fact(
            0,
            InferenceFact::dt_shape(f32::datum_type(), tvec!(1, 3, size, size)),
        )
        .and_then(InferenceModelExt::into_optimized)
        .and_then(TypedModel::into_runnable)
        .map_err(|e| {
            InferenceError::new(
                InferenceErrorKind::RuntimeFailure,
                model_id,
                format!("falha ao carregar/otimizar {model_label} no tract: {e}"),
            )
        })
}

fn run_tract_112_f32(
    plan: &TractRunnable,
    nchw_112: &[f32],
    model_id: &ModelId,
    model_label: &str,
    run_err_prefix: &str,
    output_label: &str,
) -> Result<Vec<f32>, InferenceError> {
    let size = usize::try_from(SFACE_INPUT_SIZE).unwrap_or(112);
    let expected_len = 3_usize.saturating_mul(size).saturating_mul(size);
    if nchw_112.len() != expected_len {
        return Err(InferenceError::new(
            InferenceErrorKind::InvalidInput,
            model_id.clone(),
            format!(
                "tensor {model_label} deve ter {expected_len} floats, recebido {}",
                nchw_112.len()
            ),
        ));
    }

    let tensor = Tensor::from_shape(&[1, 3, size, size], nchw_112).map_err(|e| {
        InferenceError::new(
            InferenceErrorKind::RuntimeFailure,
            model_id.clone(),
            format!("falha ao construir Tensor tract {model_label}: {e}"),
        )
    })?;

    let outputs = plan.run(tvec!(tensor.into())).map_err(|e| {
        InferenceError::new(
            InferenceErrorKind::RuntimeFailure,
            model_id.clone(),
            format!("{run_err_prefix}: {e}"),
        )
    })?;

    let out0 = outputs.first().ok_or_else(|| {
        InferenceError::new(
            InferenceErrorKind::RuntimeFailure,
            model_id.clone(),
            format!("saída `{output_label}` ausente no tract {model_label}"),
        )
    })?;

    let ram_tensor = out0.try_as_plain_ram().map_err(|e| {
        InferenceError::new(
            InferenceErrorKind::RuntimeFailure,
            model_id.clone(),
            format!("falha ao materializar `{output_label}` no tract: {e}"),
        )
    })?;
    let slice = ram_tensor.as_slice::<f32>().map_err(|e| {
        InferenceError::new(
            InferenceErrorKind::RuntimeFailure,
            model_id.clone(),
            format!("falha ao extrair `{output_label}` no tract: {e}"),
        )
    })?;

    Ok(slice.to_vec())
}

/// `BlazeFace` Short-Range face detector backed by `tract-onnx` (single-threaded pure Rust).
pub struct TractBlazeFaceDetector {
    descriptor: ModelDescriptor,
    plan: TractRunnable,
    anchors: Vec<Anchor>,
}

impl TractBlazeFaceDetector {
    /// Verifies SHA-256 against `descriptor` and loads/optimizes `BlazeFace` ONNX in `tract`
    /// (`REQ-MOD-007`).
    ///
    /// Note: `tract-onnx` without `multithread-mm` executes single-threaded regardless of
    /// `ThreadConfig`.
    ///
    /// # Errors
    ///
    /// Returns [`InferenceErrorKind::InvalidInput`] on incompatible descriptor,
    /// [`InferenceErrorKind::IntegrityCheckFailed`] on SHA-256 mismatch, or
    /// [`InferenceErrorKind::RuntimeFailure`] if `tract` fails to parse/optimize the graph.
    pub fn load(
        model_path: &Path,
        descriptor: ModelDescriptor,
        _threads: ThreadConfig,
    ) -> Result<Self, InferenceError> {
        let plan = load_tract_nchw_plan(
            model_path,
            &descriptor,
            ModelTask::FaceDetection,
            BLAZEFACE_INPUT_SIZE,
            "BlazeFace",
        )?;

        Ok(Self {
            descriptor,
            plan,
            anchors: generate_short_range_anchors(),
        })
    }

    /// Runs raw model inference on an already-preprocessed NCHW `[1, 3, 128, 128]` slice,
    /// returning `(regressors, classificators)`.
    ///
    /// # Errors
    ///
    /// Returns [`InferenceErrorKind::InvalidInput`] if `nchw_128.len() != 3 * 128 * 128` or
    /// [`InferenceErrorKind::RuntimeFailure`] on execution failure.
    pub fn infer_raw(&self, nchw_128: &[f32]) -> Result<(Vec<f32>, Vec<f32>), InferenceError> {
        let model_id = self.descriptor.id();
        let size = usize::try_from(BLAZEFACE_INPUT_SIZE).unwrap_or(128);
        let expected_len = 3_usize.saturating_mul(size).saturating_mul(size);
        if nchw_128.len() != expected_len {
            return Err(InferenceError::new(
                InferenceErrorKind::InvalidInput,
                model_id.clone(),
                format!(
                    "tensor BlazeFace deve ter {expected_len} floats, recebido {}",
                    nchw_128.len()
                ),
            ));
        }

        let tensor = Tensor::from_shape(&[1, 3, size, size], nchw_128).map_err(|e| {
            InferenceError::new(
                InferenceErrorKind::RuntimeFailure,
                model_id.clone(),
                format!("falha ao construir Tensor tract BlazeFace: {e}"),
            )
        })?;

        let outputs = self.plan.run(tvec!(tensor.into())).map_err(|e| {
            InferenceError::new(
                InferenceErrorKind::RuntimeFailure,
                model_id.clone(),
                format!("falha na execução tract BlazeFace: {e}"),
            )
        })?;

        let out0 = outputs.first().ok_or_else(|| {
            InferenceError::new(
                InferenceErrorKind::RuntimeFailure,
                model_id.clone(),
                "saída 0 (`regressors`) ausente no tract BlazeFace",
            )
        })?;
        let out1 = outputs.get(1).ok_or_else(|| {
            InferenceError::new(
                InferenceErrorKind::RuntimeFailure,
                model_id.clone(),
                "saída 1 (`classificators`) ausente no tract BlazeFace",
            )
        })?;

        let reg_plain = out0.try_as_plain_ram().map_err(|e| {
            InferenceError::new(
                InferenceErrorKind::RuntimeFailure,
                model_id.clone(),
                format!("falha ao materializar `regressors` no tract: {e}"),
            )
        })?;
        let reg_slice = reg_plain.as_slice::<f32>().map_err(|e| {
            InferenceError::new(
                InferenceErrorKind::RuntimeFailure,
                model_id.clone(),
                format!("falha ao extrair `regressors` no tract: {e}"),
            )
        })?;
        let cls_plain = out1.try_as_plain_ram().map_err(|e| {
            InferenceError::new(
                InferenceErrorKind::RuntimeFailure,
                model_id.clone(),
                format!("falha ao materializar `classificators` no tract: {e}"),
            )
        })?;
        let cls_slice = cls_plain.as_slice::<f32>().map_err(|e| {
            InferenceError::new(
                InferenceErrorKind::RuntimeFailure,
                model_id.clone(),
                format!("falha ao extrair `classificators` no tract: {e}"),
            )
        })?;

        if reg_slice.len() != BLAZEFACE_NUM_ANCHORS * 16 || cls_slice.len() != BLAZEFACE_NUM_ANCHORS
        {
            return Err(InferenceError::new(
                InferenceErrorKind::RuntimeFailure,
                model_id.clone(),
                format!(
                    "dimensões inesperadas em BlazeFace tract: reg={}, cls={}",
                    reg_slice.len(),
                    cls_slice.len()
                ),
            ));
        }

        Ok((reg_slice.to_vec(), cls_slice.to_vec()))
    }

    /// Detects faces along with their 6 keypoints in upright real-scene pixel coordinates.
    ///
    /// # Errors
    ///
    /// Returns [`InferenceError`] on invalid frame layout or runtime execution error.
    pub fn detect_with_keypoints(
        &self,
        frame: &FrameRef<'_>,
    ) -> Result<Vec<DetectedFace>, InferenceError> {
        let mut frame_scratch = FrameScratch::new();
        let mut bf_scratch = BlazeFaceScratch::new();
        self.detect_with_keypoints_with_scratch(frame, &mut frame_scratch, &mut bf_scratch)
    }

    /// Detects faces along with their 6 keypoints reusing caller-provided scratch buffers.
    ///
    /// # Errors
    ///
    /// Returns [`InferenceError`] on invalid frame layout or runtime execution error.
    pub fn detect_with_keypoints_with_scratch(
        &self,
        frame: &FrameRef<'_>,
        frame_scratch: &mut FrameScratch,
        bf_scratch: &mut BlazeFaceScratch,
    ) -> Result<Vec<DetectedFace>, InferenceError> {
        let model_id = self.descriptor.id();
        let tf = preprocess_letterbox_nchw_into(
            frame,
            BLAZEFACE_INPUT_SIZE,
            BLAZEFACE_INPUT_SIZE,
            ChannelOrder::Rgb,
            Normalization::MinusOneToOne,
            model_id,
            &mut frame_scratch.detector_nchw,
        )?;
        let (reg, cls) = self.infer_raw(&frame_scratch.detector_nchw)?;
        decode_and_nms_with_scratch(
            &reg,
            &cls,
            &self.anchors,
            &tf,
            model_id,
            DEFAULT_SCORE_THRESHOLD,
            DEFAULT_IOU_THRESHOLD,
            bf_scratch,
        )
    }
}

impl FaceDetector for TractBlazeFaceDetector {
    fn descriptor(&self) -> &ModelDescriptor {
        &self.descriptor
    }

    fn detect(&self, frame: &FrameRef<'_>) -> Result<Vec<FaceDetection>, InferenceError> {
        let faces = self.detect_with_keypoints(frame)?;
        Ok(faces.into_iter().map(|f| f.detection).collect())
    }
}

/// `OpenCV` `SFace` 128-D face embedder backed by `tract-onnx` (single-threaded pure Rust).
pub struct TractSfaceEmbedder {
    descriptor: ModelDescriptor,
    plan: TractRunnable,
}

impl TractSfaceEmbedder {
    /// Verifies SHA-256 against `descriptor` and loads/optimizes `SFace` ONNX in `tract`
    /// (`REQ-MOD-007`).
    ///
    /// # Errors
    ///
    /// Returns [`InferenceErrorKind::InvalidInput`] on incompatible descriptor,
    /// [`InferenceErrorKind::IntegrityCheckFailed`] on SHA-256 mismatch, or
    /// [`InferenceErrorKind::RuntimeFailure`] if `tract` fails to parse/optimize the graph.
    pub fn load(
        model_path: &Path,
        descriptor: ModelDescriptor,
        _threads: ThreadConfig,
    ) -> Result<Self, InferenceError> {
        let plan = load_tract_nchw_plan(
            model_path,
            &descriptor,
            ModelTask::FaceEmbedding,
            SFACE_INPUT_SIZE,
            "SFace",
        )?;

        Ok(Self { descriptor, plan })
    }

    /// Extracts a raw 128-D embedding from an already-aligned BGR NCHW `[1, 3, 112, 112]` tensor.
    ///
    /// # Errors
    ///
    /// Returns [`InferenceErrorKind::InvalidInput`] if slice length mismatches or
    /// [`InferenceErrorKind::RuntimeFailure`] on execution error.
    pub fn embed_aligned_nchw(&self, nchw_bgr_112: &[f32]) -> Result<Vec<f32>, InferenceError> {
        run_tract_112_f32(
            &self.plan,
            nchw_bgr_112,
            self.descriptor.id(),
            "SFace",
            "falha na execução tract SFace",
            "fc1",
        )
    }

    /// Aligns `frame` via Umeyama 112x112 using `BlazeFace` `keypoints` and extracts the embedding.
    ///
    /// # Errors
    ///
    /// Returns [`InferenceError`] if alignment or inference fails.
    pub fn embed_with_keypoints(
        &self,
        frame: &FrameRef<'_>,
        keypoints: &[Point2f; 6],
    ) -> Result<Vec<f32>, InferenceError> {
        let aligned = align_face_112x112(frame, keypoints, self.descriptor.id())?;
        self.embed_aligned_nchw(&aligned)
    }

    /// Aligns `frame` via Umeyama 112x112 reusing `frame_scratch.align_nchw` and extracts the embedding.
    ///
    /// # Errors
    ///
    /// Returns [`InferenceError`] if alignment or inference fails.
    pub fn embed_with_keypoints_with_scratch(
        &self,
        frame: &FrameRef<'_>,
        keypoints: &[Point2f; 6],
        frame_scratch: &mut FrameScratch,
    ) -> Result<Vec<f32>, InferenceError> {
        align_face_112x112_into(
            frame,
            keypoints,
            ChannelOrder::Bgr,
            self.descriptor.id(),
            &mut frame_scratch.align_nchw,
        )?;
        self.embed_aligned_nchw(&frame_scratch.align_nchw)
    }
}

impl FaceEmbedder for TractSfaceEmbedder {
    fn descriptor(&self) -> &ModelDescriptor {
        &self.descriptor
    }

    fn embed(
        &self,
        frame: &FrameRef<'_>,
        face: Option<&FaceDetection>,
    ) -> Result<Vec<f32>, InferenceError> {
        let bbox = face.map(FaceDetection::bbox);
        let nchw = preprocess_crop_nchw(
            frame,
            bbox.as_ref(),
            SFACE_INPUT_SIZE,
            SFACE_INPUT_SIZE,
            ChannelOrder::Bgr,
            Normalization::RawZeroTo255,
            self.descriptor.id(),
        )?;
        self.embed_aligned_nchw(&nchw)
    }
}

/// `OpenCV Zoo` `eDifFIQA(T)` facial quality assessor backed by `tract-onnx` (single-threaded pure Rust).
pub struct TractEdiffiqaQualityAssessor {
    descriptor: ModelDescriptor,
    plan: TractRunnable,
}

impl TractEdiffiqaQualityAssessor {
    /// Verifies SHA-256 against `descriptor` and loads/optimizes `eDifFIQA(T)` ONNX in `tract`
    /// (`REQ-MOD-007`).
    ///
    /// # Errors
    ///
    /// Returns [`InferenceErrorKind::InvalidInput`] on incompatible descriptor,
    /// [`InferenceErrorKind::IntegrityCheckFailed`] on SHA-256 mismatch, or
    /// [`InferenceErrorKind::RuntimeFailure`] if `tract` fails to parse/optimize the graph.
    pub fn load(
        model_path: &Path,
        descriptor: ModelDescriptor,
        _threads: ThreadConfig,
    ) -> Result<Self, InferenceError> {
        let plan = load_tract_nchw_plan(
            model_path,
            &descriptor,
            ModelTask::QualityAssessment,
            EDIFFIQA_INPUT_SIZE,
            "eDifFIQA(T)",
        )?;

        Ok(Self { descriptor, plan })
    }

    /// Evaluates raw scalar quality output from an aligned RGB NCHW `[1, 3, 112, 112]` tensor
    /// normalized in `[-1.0, 1.0]`.
    ///
    /// # Errors
    ///
    /// Returns [`InferenceErrorKind::InvalidInput`] if slice length mismatches or
    /// [`InferenceErrorKind::RuntimeFailure`] if execution fails or output length is not 1.
    pub fn infer_raw(&self, nchw_rgb_112: &[f32]) -> Result<f32, InferenceError> {
        let out = run_tract_112_f32(
            &self.plan,
            nchw_rgb_112,
            self.descriptor.id(),
            "eDifFIQA(T)",
            "falha na execução tract eDifFIQA(T)",
            "output",
        )?;
        if out.len() != 1 {
            return Err(InferenceError::new(
                InferenceErrorKind::RuntimeFailure,
                self.descriptor.id().clone(),
                format!(
                    "saída de eDifFIQA(T) deve ter 1 escalar, recebido {}",
                    out.len()
                ),
            ));
        }
        Ok(out.first().copied().unwrap_or(f32::NAN))
    }

    /// Evaluates a [`QualityAssessment`] from an already-aligned RGB NCHW `[1, 3, 112, 112]` tensor
    /// normalized in `[-1.0, 1.0]`.
    ///
    /// # Errors
    ///
    /// Returns [`InferenceError`] if inference fails or output is non-finite.
    pub fn assess_aligned_nchw(
        &self,
        nchw_rgb_112: &[f32],
    ) -> Result<QualityAssessment, InferenceError> {
        let out = run_tract_112_f32(
            &self.plan,
            nchw_rgb_112,
            self.descriptor.id(),
            "eDifFIQA(T)",
            "falha na execução tract eDifFIQA(T)",
            "output",
        )?;
        let score = interpret_ediffiqa_output(&out, self.descriptor.id())?;
        Ok(QualityAssessment::new(
            score,
            Vec::new(),
            SignalOrigin::Model(self.descriptor.id().clone()),
        ))
    }

    /// Aligns `frame` via Umeyama 112x112 RGB `[-1.0, 1.0]` using `BlazeFace` `keypoints` and
    /// evaluates facial quality.
    ///
    /// # Errors
    ///
    /// Returns [`InferenceError`] if alignment, inference, or score validation fails.
    pub fn assess_with_keypoints(
        &self,
        frame: &FrameRef<'_>,
        keypoints: &[Point2f; 6],
    ) -> Result<QualityAssessment, InferenceError> {
        let mut scratch = FrameScratch::new();
        self.assess_with_keypoints_with_scratch(frame, keypoints, &mut scratch)
    }

    /// Aligns `frame` via Umeyama 112x112 RGB `[-1.0, 1.0]` reusing `frame_scratch.align_nchw`
    /// and evaluates facial quality.
    ///
    /// # Errors
    ///
    /// Returns [`InferenceError`] if alignment, inference, or score validation fails.
    pub fn assess_with_keypoints_with_scratch(
        &self,
        frame: &FrameRef<'_>,
        keypoints: &[Point2f; 6],
        frame_scratch: &mut FrameScratch,
    ) -> Result<QualityAssessment, InferenceError> {
        align_face_112x112_normalized_into(
            frame,
            keypoints,
            ChannelOrder::Rgb,
            Normalization::MinusOneToOne,
            self.descriptor.id(),
            &mut frame_scratch.align_nchw,
        )?;
        self.assess_aligned_nchw(&frame_scratch.align_nchw)
    }
}

impl QualityAssessor for TractEdiffiqaQualityAssessor {
    fn descriptor(&self) -> &ModelDescriptor {
        &self.descriptor
    }

    fn assess(
        &self,
        frame: &FrameRef<'_>,
        face: Option<&FaceDetection>,
    ) -> Result<QualityAssessment, InferenceError> {
        let bbox = face.map(FaceDetection::bbox);
        let nchw = preprocess_crop_nchw(
            frame,
            bbox.as_ref(),
            EDIFFIQA_INPUT_SIZE,
            EDIFFIQA_INPUT_SIZE,
            ChannelOrder::Rgb,
            Normalization::MinusOneToOne,
            self.descriptor.id(),
        )?;
        self.assess_aligned_nchw(&nchw)
    }
}
