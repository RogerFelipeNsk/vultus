//! ONNX Runtime (`ort` + `load-dynamic`) implementations of [`FaceDetector`] and [`FaceEmbedder`].

use std::path::Path;
use std::sync::{Arc, Mutex, OnceLock};

use ort::environment::Environment;
use ort::session::Session;
use ort::value::TensorRef;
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

static ORT_ENV: OnceLock<Result<Environment, String>> = OnceLock::new();

/// Initializes the global ONNX Runtime [`Environment`] once from a verified `libonnxruntime`
/// dynamic library path (`load-dynamic`).
///
/// # Errors
///
/// Returns [`InferenceErrorKind::ModelNotLoaded`] if the shared library cannot be loaded.
pub fn init_ort_from_dylib(
    dylib_path: &Path,
    descriptor: &ModelDescriptor,
) -> Result<&'static Environment, InferenceError> {
    let res = ORT_ENV.get_or_init(|| {
        let silent_logger: ort::logging::LoggerFunction =
            Arc::new(|_level, _category, _id, _code_loc, _msg| {});
        ort::init_from(dylib_path)
            .map_err(|e| format!("falha ao carregar dylib ORT {}: {e}", dylib_path.display()))?
            .with_name("vultus")
            .with_telemetry(false)
            .with_logger(silent_logger)
            .build()
            .map_err(|e| format!("falha ao inicializar Environment ORT: {e}"))
    });

    match res {
        Ok(env) => Ok(env),
        Err(msg) => Err(InferenceError::new(
            InferenceErrorKind::ModelNotLoaded,
            descriptor.id().clone(),
            msg.clone(),
        )),
    }
}

fn build_session(
    env: &Environment,
    bytes: &[u8],
    threads: ThreadConfig,
    descriptor: &ModelDescriptor,
) -> Result<Session, InferenceError> {
    let model_id = descriptor.id().clone();
    let mut builder = Session::builder(env).map_err(|e| {
        InferenceError::new(
            InferenceErrorKind::RuntimeFailure,
            model_id.clone(),
            format!("falha ao criar SessionBuilder ORT: {e}"),
        )
    })?;

    if threads == ThreadConfig::SingleThread {
        builder = builder
            .with_intra_threads(1)
            .map_err(|e| {
                InferenceError::new(
                    InferenceErrorKind::RuntimeFailure,
                    model_id.clone(),
                    format!("falha ao configurar intra_threads=1 no ORT: {e}"),
                )
            })?
            .with_inter_threads(1)
            .map_err(|e| {
                InferenceError::new(
                    InferenceErrorKind::RuntimeFailure,
                    model_id.clone(),
                    format!("falha ao configurar inter_threads=1 no ORT: {e}"),
                )
            })?;
    }

    builder.commit_from_memory(bytes).map_err(|e| {
        InferenceError::new(
            InferenceErrorKind::RuntimeFailure,
            model_id,
            format!("falha ao carregar modelo ONNX no ORT: {e}"),
        )
    })
}

fn load_ort_112_session(
    model_path: &Path,
    dylib_path: &Path,
    descriptor: &ModelDescriptor,
    expected_task: ModelTask,
    expected_size: u32,
    model_label: &str,
    threads: ThreadConfig,
) -> Result<Session, InferenceError> {
    if descriptor.task() != expected_task
        || descriptor.input_dimensions() != (expected_size, expected_size)
    {
        return Err(InferenceError::new(
            InferenceErrorKind::InvalidInput,
            descriptor.id().clone(),
            format!(
                "ModelDescriptor incompatível com {model_label} {expected_size}x{expected_size}"
            ),
        ));
    }

    let bytes = verify_and_read_model(model_path, descriptor)?;
    let env = init_ort_from_dylib(dylib_path, descriptor)?;
    build_session(env, &bytes, threads, descriptor)
}

fn run_ort_112_f32(
    session: &Mutex<Session>,
    nchw_112: &[f32],
    model_id: &ModelId,
    model_label: &str,
    input_name: &str,
    output_name: &str,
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

    let input = TensorRef::from_array_view(([1_usize, 3, size, size], nchw_112)).map_err(|e| {
        InferenceError::new(
            InferenceErrorKind::RuntimeFailure,
            model_id.clone(),
            format!("falha ao construir TensorRef {model_label}: {e}"),
        )
    })?;

    let mut guard = session.lock().map_err(|_| {
        InferenceError::new(
            InferenceErrorKind::RuntimeFailure,
            model_id.clone(),
            format!("mutex da sessão ORT {model_label} envenenado"),
        )
    })?;

    let outputs = guard.run(ort::inputs![input_name => input]).map_err(|e| {
        InferenceError::new(
            InferenceErrorKind::RuntimeFailure,
            model_id.clone(),
            format!("falha na execução ORT {model_label}: {e}"),
        )
    })?;

    let out_val = outputs.get(output_name).ok_or_else(|| {
        InferenceError::new(
            InferenceErrorKind::RuntimeFailure,
            model_id.clone(),
            format!("saída `{output_name}` ausente no modelo {model_label}"),
        )
    })?;

    let (_, out_slice) = out_val.try_extract_tensor::<f32>().map_err(|e| {
        InferenceError::new(
            InferenceErrorKind::RuntimeFailure,
            model_id.clone(),
            format!("falha ao extrair `{output_name}`: {e}"),
        )
    })?;

    Ok(out_slice.to_vec())
}

/// `BlazeFace` Short-Range face detector backed by ONNX Runtime (`ort`).
pub struct OrtBlazeFaceDetector {
    descriptor: ModelDescriptor,
    session: Mutex<Session>,
    anchors: Vec<Anchor>,
}

impl OrtBlazeFaceDetector {
    /// Verifies SHA-256 against `descriptor`, initializes ORT from `dylib_path`, and loads the
    /// `BlazeFace` ONNX model (`REQ-MOD-007`).
    ///
    /// # Errors
    ///
    /// Returns [`InferenceErrorKind::InvalidInput`] if task/dimensions do not match `BlazeFace`,
    /// [`InferenceErrorKind::IntegrityCheckFailed`] on SHA-256 mismatch, or
    /// [`InferenceErrorKind::ModelNotLoaded`] / [`InferenceErrorKind::RuntimeFailure`] on load failure.
    pub fn load(
        model_path: &Path,
        dylib_path: &Path,
        descriptor: ModelDescriptor,
        threads: ThreadConfig,
    ) -> Result<Self, InferenceError> {
        if descriptor.task() != ModelTask::FaceDetection
            || descriptor.input_dimensions() != (BLAZEFACE_INPUT_SIZE, BLAZEFACE_INPUT_SIZE)
        {
            return Err(InferenceError::new(
                InferenceErrorKind::InvalidInput,
                descriptor.id().clone(),
                "ModelDescriptor incompatível com BlazeFace 128x128",
            ));
        }

        let bytes = verify_and_read_model(model_path, &descriptor)?;
        let env = init_ort_from_dylib(dylib_path, &descriptor)?;
        let session = build_session(env, &bytes, threads, &descriptor)?;
        Ok(Self {
            descriptor,
            session: Mutex::new(session),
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
        let expected_len = 3_usize
            .saturating_mul(usize::try_from(BLAZEFACE_INPUT_SIZE).unwrap_or(128))
            .saturating_mul(usize::try_from(BLAZEFACE_INPUT_SIZE).unwrap_or(128));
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

        let input = TensorRef::from_array_view((
            [
                1_usize,
                3,
                usize::try_from(BLAZEFACE_INPUT_SIZE).unwrap_or(128),
                usize::try_from(BLAZEFACE_INPUT_SIZE).unwrap_or(128),
            ],
            nchw_128,
        ))
        .map_err(|e| {
            InferenceError::new(
                InferenceErrorKind::RuntimeFailure,
                model_id.clone(),
                format!("falha ao construir TensorRef BlazeFace: {e}"),
            )
        })?;

        let mut guard = self.session.lock().map_err(|_| {
            InferenceError::new(
                InferenceErrorKind::RuntimeFailure,
                model_id.clone(),
                "mutex da sessão ORT BlazeFace envenenado",
            )
        })?;

        let outputs = guard.run(ort::inputs!["input" => input]).map_err(|e| {
            InferenceError::new(
                InferenceErrorKind::RuntimeFailure,
                model_id.clone(),
                format!("falha na execução ORT BlazeFace: {e}"),
            )
        })?;

        let reg_val = outputs.get("regressors").ok_or_else(|| {
            InferenceError::new(
                InferenceErrorKind::RuntimeFailure,
                model_id.clone(),
                "saída `regressors` ausente no modelo BlazeFace",
            )
        })?;
        let cls_val = outputs.get("classificators").ok_or_else(|| {
            InferenceError::new(
                InferenceErrorKind::RuntimeFailure,
                model_id.clone(),
                "saída `classificators` ausente no modelo BlazeFace",
            )
        })?;

        let (_, reg_slice) = reg_val.try_extract_tensor::<f32>().map_err(|e| {
            InferenceError::new(
                InferenceErrorKind::RuntimeFailure,
                model_id.clone(),
                format!("falha ao extrair `regressors`: {e}"),
            )
        })?;
        let (_, cls_slice) = cls_val.try_extract_tensor::<f32>().map_err(|e| {
            InferenceError::new(
                InferenceErrorKind::RuntimeFailure,
                model_id.clone(),
                format!("falha ao extrair `classificators`: {e}"),
            )
        })?;

        if reg_slice.len() != BLAZEFACE_NUM_ANCHORS * 16 || cls_slice.len() != BLAZEFACE_NUM_ANCHORS
        {
            return Err(InferenceError::new(
                InferenceErrorKind::RuntimeFailure,
                model_id.clone(),
                format!(
                    "dimensões inesperadas em BlazeFace ORT: reg={}, cls={}",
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

impl FaceDetector for OrtBlazeFaceDetector {
    fn descriptor(&self) -> &ModelDescriptor {
        &self.descriptor
    }

    fn detect(&self, frame: &FrameRef<'_>) -> Result<Vec<FaceDetection>, InferenceError> {
        let faces = self.detect_with_keypoints(frame)?;
        Ok(faces.into_iter().map(|f| f.detection).collect())
    }
}

/// `OpenCV` `SFace` 128-D face embedder backed by ONNX Runtime (`ort`).
pub struct OrtSfaceEmbedder {
    descriptor: ModelDescriptor,
    session: Mutex<Session>,
}

impl OrtSfaceEmbedder {
    /// Verifies SHA-256 against `descriptor`, initializes ORT from `dylib_path`, and loads `SFace`
    /// (`REQ-MOD-007`).
    ///
    /// # Errors
    ///
    /// Returns [`InferenceErrorKind::InvalidInput`] if task/dimensions do not match `SFace` 112x112,
    /// [`InferenceErrorKind::IntegrityCheckFailed`] on SHA-256 mismatch, or
    /// [`InferenceErrorKind::ModelNotLoaded`] / [`InferenceErrorKind::RuntimeFailure`] on load failure.
    pub fn load(
        model_path: &Path,
        dylib_path: &Path,
        descriptor: ModelDescriptor,
        threads: ThreadConfig,
    ) -> Result<Self, InferenceError> {
        let session = load_ort_112_session(
            model_path,
            dylib_path,
            &descriptor,
            ModelTask::FaceEmbedding,
            SFACE_INPUT_SIZE,
            "SFace",
            threads,
        )?;
        Ok(Self {
            descriptor,
            session: Mutex::new(session),
        })
    }

    /// Extracts a raw 128-D embedding from an already-aligned BGR NCHW `[1, 3, 112, 112]` tensor.
    ///
    /// # Errors
    ///
    /// Returns [`InferenceErrorKind::InvalidInput`] if slice length mismatches or
    /// [`InferenceErrorKind::RuntimeFailure`] on execution error.
    pub fn embed_aligned_nchw(&self, nchw_bgr_112: &[f32]) -> Result<Vec<f32>, InferenceError> {
        run_ort_112_f32(
            &self.session,
            nchw_bgr_112,
            self.descriptor.id(),
            "SFace",
            "data",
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

impl FaceEmbedder for OrtSfaceEmbedder {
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

/// `OpenCV Zoo` `eDifFIQA(T)` facial quality assessor backed by ONNX Runtime (`ort`).
pub struct OrtEdiffiqaQualityAssessor {
    descriptor: ModelDescriptor,
    session: Mutex<Session>,
}

impl OrtEdiffiqaQualityAssessor {
    /// Verifies SHA-256 against `descriptor`, initializes ORT from `dylib_path`, and loads
    /// `eDifFIQA(T)` (`REQ-MOD-007`).
    ///
    /// # Errors
    ///
    /// Returns [`InferenceErrorKind::InvalidInput`] if task/dimensions do not match `112x112`,
    /// [`InferenceErrorKind::IntegrityCheckFailed`] on SHA-256 mismatch, or
    /// [`InferenceErrorKind::ModelNotLoaded`] / [`InferenceErrorKind::RuntimeFailure`] on load failure.
    pub fn load(
        model_path: &Path,
        dylib_path: &Path,
        descriptor: ModelDescriptor,
        threads: ThreadConfig,
    ) -> Result<Self, InferenceError> {
        let session = load_ort_112_session(
            model_path,
            dylib_path,
            &descriptor,
            ModelTask::QualityAssessment,
            EDIFFIQA_INPUT_SIZE,
            "eDifFIQA(T)",
            threads,
        )?;
        Ok(Self {
            descriptor,
            session: Mutex::new(session),
        })
    }

    /// Evaluates raw scalar quality output from an aligned RGB NCHW `[1, 3, 112, 112]` tensor
    /// normalized in `[-1.0, 1.0]`.
    ///
    /// # Errors
    ///
    /// Returns [`InferenceErrorKind::InvalidInput`] if slice length mismatches or
    /// [`InferenceErrorKind::RuntimeFailure`] if execution fails or output length is not 1.
    pub fn infer_raw(&self, nchw_rgb_112: &[f32]) -> Result<f32, InferenceError> {
        let out = run_ort_112_f32(
            &self.session,
            nchw_rgb_112,
            self.descriptor.id(),
            "eDifFIQA(T)",
            "input",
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
        let out = run_ort_112_f32(
            &self.session,
            nchw_rgb_112,
            self.descriptor.id(),
            "eDifFIQA(T)",
            "input",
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

impl QualityAssessor for OrtEdiffiqaQualityAssessor {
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
