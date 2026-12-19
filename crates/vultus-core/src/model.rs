//! Replaceable model-layer abstractions and integrity metadata (`REQ-MOD-001`, `REQ-MOD-007`).

use core::fmt;

use crate::error::{Error, ErrorCode};
use crate::frame::FrameRef;
use crate::signals::{LivenessAssessment, QualityAssessment, Score, SignalOrigin};

/// Maximum UTF-8 byte length for model name or version (bounded for template binary encoding).
const MAX_MODEL_STR_BYTES: usize = 255;

/// Unique identifier of a biometric model and its version (`REQ-TPL-004`, `REQ-MOD-001`).
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ModelId {
    name: String,
    version: String,
}

impl ModelId {
    /// Creates a validated [`ModelId`] (`1..=255` UTF-8 bytes for both `name` and `version`).
    ///
    /// # Errors
    ///
    /// Returns [`ErrorCode::InvalidTemplate`] if `name` or `version` is empty or exceeds 255 bytes.
    pub fn new(name: impl Into<String>, version: impl Into<String>) -> Result<Self, Error> {
        let name = name.into();
        let version = version.into();

        if name.trim().is_empty() || name.len() > MAX_MODEL_STR_BYTES {
            return Err(Error::new(
                ErrorCode::InvalidTemplate,
                "nome do modelo deve ter entre 1 e 255 bytes",
            ));
        }
        if version.trim().is_empty() || version.len() > MAX_MODEL_STR_BYTES {
            return Err(Error::new(
                ErrorCode::InvalidTemplate,
                "versão do modelo deve ter entre 1 e 255 bytes",
            ));
        }

        Ok(Self { name, version })
    }

    /// Returns the model name.
    #[must_use]
    pub fn name(&self) -> &str {
        &self.name
    }

    /// Returns the model version.
    #[must_use]
    pub fn version(&self) -> &str {
        &self.version
    }
}

impl fmt::Display for ModelId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}@{}", self.name, self.version)
    }
}

/// Biometric task performed by a model (`REQ-MOD-001`).
#[non_exhaustive]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ModelTask {
    /// Face bounding box and landmark detection.
    FaceDetection,
    /// Facial image quality assessment.
    QualityAssessment,
    /// Face feature vector (embedding) extraction.
    FaceEmbedding,
    /// Passive presentation attack detection (PAD / liveness).
    PresentationAttackDetection,
}

/// Descriptor carrying model identity, expected SHA-256 digest, and input geometry
/// (`REQ-MOD-001`, `REQ-MOD-007`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModelDescriptor {
    id: ModelId,
    task: ModelTask,
    expected_sha256: [u8; 32],
    input_width: u32,
    input_height: u32,
}

impl ModelDescriptor {
    /// Creates a validated [`ModelDescriptor`].
    ///
    /// # Errors
    ///
    /// Returns [`ErrorCode::InferenceFailed`] if `input_width == 0` or `input_height == 0`.
    pub fn new(
        id: ModelId,
        task: ModelTask,
        expected_sha256: [u8; 32],
        input_width: u32,
        input_height: u32,
    ) -> Result<Self, Error> {
        if input_width == 0 || input_height == 0 {
            return Err(Error::new(
                ErrorCode::InferenceFailed,
                "dimensões de entrada do modelo devem ser maiores que zero",
            ));
        }
        Ok(Self {
            id,
            task,
            expected_sha256,
            input_width,
            input_height,
        })
    }

    /// Returns the model identifier.
    #[must_use]
    pub const fn id(&self) -> &ModelId {
        &self.id
    }

    /// Returns the model task.
    #[must_use]
    pub const fn task(&self) -> ModelTask {
        self.task
    }

    /// Returns the expected SHA-256 digest of the model weights (`REQ-MOD-007`).
    #[must_use]
    pub const fn expected_sha256(&self) -> &[u8; 32] {
        &self.expected_sha256
    }

    /// Returns the expected input tensor `(width, height)` in pixels.
    #[must_use]
    pub const fn input_dimensions(&self) -> (u32, u32) {
        (self.input_width, self.input_height)
    }
}

/// Categories of inference-layer failure (`REQ-MOD-001`, `REQ-MOD-007`).
#[non_exhaustive]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum InferenceErrorKind {
    /// Model weights were not loaded or initialized.
    ModelNotLoaded,
    /// Model digest verification failed (`REQ-MOD-007`).
    IntegrityCheckFailed,
    /// Input frame or face crop was incompatible with model expectations.
    InvalidInput,
    /// Underlying ML runtime reported an execution error.
    RuntimeFailure,
    /// Inference exceeded its execution budget.
    Timeout,
}

/// Error produced by inference runtime implementations behind the model-layer traits (`REQ-MOD-001`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InferenceError {
    kind: InferenceErrorKind,
    model: ModelId,
    message: String,
}

impl InferenceError {
    /// Creates a new inference error tied to a [`ModelId`].
    #[must_use]
    pub fn new(kind: InferenceErrorKind, model: ModelId, message: impl Into<String>) -> Self {
        Self {
            kind,
            model,
            message: message.into(),
        }
    }

    /// Returns the inference failure category.
    #[must_use]
    pub const fn kind(&self) -> InferenceErrorKind {
        self.kind
    }

    /// Returns the model associated with the error.
    #[must_use]
    pub const fn model(&self) -> &ModelId {
        &self.model
    }

    /// Returns the diagnostic message.
    #[must_use]
    pub fn message(&self) -> &str {
        &self.message
    }
}

impl fmt::Display for InferenceError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "inferência falhou em {}: {}", self.model, self.message)
    }
}

impl std::error::Error for InferenceError {}

impl From<InferenceError> for Error {
    fn from(value: InferenceError) -> Self {
        Self::new(ErrorCode::InferenceFailed, value.to_string())
    }
}

/// Axis-aligned normalized or pixel bounding box produced by a face detector.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BoundingBox {
    x: f32,
    y: f32,
    width: f32,
    height: f32,
}

impl BoundingBox {
    /// Creates a validated [`BoundingBox`] rejecting non-finite values or non-positive extents.
    ///
    /// # Errors
    ///
    /// Returns [`ErrorCode::InvalidSignalValue`] if coordinates are non-finite or `width`/`height`
    /// are non-positive.
    pub fn new(x: f32, y: f32, width: f32, height: f32) -> Result<Self, Error> {
        if !x.is_finite()
            || !y.is_finite()
            || !width.is_finite()
            || !height.is_finite()
            || width <= 0.0
            || height <= 0.0
        {
            return Err(Error::new(
                ErrorCode::InvalidSignalValue,
                "bounding box requer coordenadas finitas e dimensões positivas",
            ));
        }
        Ok(Self {
            x,
            y,
            width,
            height,
        })
    }

    /// Returns left X coordinate.
    #[must_use]
    pub const fn x(self) -> f32 {
        self.x
    }

    /// Returns top Y coordinate.
    #[must_use]
    pub const fn y(self) -> f32 {
        self.y
    }

    /// Returns box width.
    #[must_use]
    pub const fn width(self) -> f32 {
        self.width
    }

    /// Returns box height.
    #[must_use]
    pub const fn height(self) -> f32 {
        self.height
    }
}

/// Detected face candidate emitted by a [`FaceDetector`].
#[derive(Debug, Clone, PartialEq)]
pub struct FaceDetection {
    bbox: BoundingBox,
    confidence: Score,
    origin: SignalOrigin,
}

impl FaceDetection {
    /// Creates a [`FaceDetection`] with its bounding box, confidence [`Score`], and origin.
    #[must_use]
    pub const fn new(bbox: BoundingBox, confidence: Score, origin: SignalOrigin) -> Self {
        Self {
            bbox,
            confidence,
            origin,
        }
    }

    /// Returns the detected bounding box.
    #[must_use]
    pub const fn bbox(&self) -> BoundingBox {
        self.bbox
    }

    /// Returns detection confidence in `[0.0, 1.0]`.
    #[must_use]
    pub const fn confidence(&self) -> Score {
        self.confidence
    }

    /// Returns the model or heuristic origin that produced this detection.
    #[must_use]
    pub const fn origin(&self) -> &SignalOrigin {
        &self.origin
    }
}

/// Abstract face detection backend (`REQ-MOD-001`).
pub trait FaceDetector {
    /// Returns metadata and expected digest for the loaded model (`REQ-MOD-007`).
    fn descriptor(&self) -> &ModelDescriptor;

    /// Detects faces in `frame`.
    ///
    /// # Errors
    ///
    /// Returns [`InferenceError`] if the runtime cannot process `frame`.
    fn detect(&self, frame: &FrameRef<'_>) -> Result<Vec<FaceDetection>, InferenceError>;
}

/// Abstract facial quality assessment backend (`REQ-MOD-001`, `REQ-ENR-002`).
pub trait QualityAssessor {
    /// Returns metadata and expected digest for the loaded model (`REQ-MOD-007`).
    fn descriptor(&self) -> &ModelDescriptor;

    /// Evaluates facial quality for `frame` and optional prior `face` detection.
    ///
    /// # Errors
    ///
    /// Returns [`InferenceError`] if quality evaluation fails.
    fn assess(
        &self,
        frame: &FrameRef<'_>,
        face: Option<&FaceDetection>,
    ) -> Result<QualityAssessment, InferenceError>;
}

/// Abstract face embedding extractor backend (`REQ-MOD-001`, `REQ-TPL-004`).
pub trait FaceEmbedder {
    /// Returns metadata and expected digest for the loaded model (`REQ-MOD-007`).
    fn descriptor(&self) -> &ModelDescriptor;

    /// Extracts a raw embedding vector from `frame` and optional prior `face` detection.
    ///
    /// # Errors
    ///
    /// Returns [`InferenceError`] if embedding extraction fails.
    fn embed(
        &self,
        frame: &FrameRef<'_>,
        face: Option<&FaceDetection>,
    ) -> Result<Vec<f32>, InferenceError>;
}

/// Abstract presentation attack detection (PAD / liveness) backend (`REQ-MOD-001`, `REQ-LIV-001`).
pub trait PresentationAttackDetector {
    /// Returns metadata and expected digest for the loaded model (`REQ-MOD-007`).
    fn descriptor(&self) -> &ModelDescriptor;

    /// Evaluates presentation attack / liveness risk for `frame` and optional `face`.
    ///
    /// # Errors
    ///
    /// Returns [`InferenceError`] if PAD inference fails.
    fn assess_presentation(
        &self,
        frame: &FrameRef<'_>,
        face: Option<&FaceDetection>,
    ) -> Result<LivenessAssessment, InferenceError>;
}

#[cfg(test)]
mod tests {
    use super::{
        BoundingBox, InferenceError, InferenceErrorKind, ModelDescriptor, ModelId, ModelTask,
    };
    use crate::error::ErrorCode;

    #[test]
    fn model_id_and_descriptor_validation() {
        let id = ModelId::new("mobilefacenet", "1.0.0").unwrap();
        assert_eq!(id.name(), "mobilefacenet");
        assert_eq!(id.version(), "1.0.0");

        let empty = ModelId::new("", "1.0.0");
        assert_eq!(empty.unwrap_err().code(), ErrorCode::InvalidTemplate);

        let too_long = ModelId::new("a".repeat(256), "1.0.0");
        assert_eq!(too_long.unwrap_err().code(), ErrorCode::InvalidTemplate);

        let desc = ModelDescriptor::new(id.clone(), ModelTask::FaceEmbedding, [0xAA; 32], 112, 112)
            .unwrap();
        assert_eq!(desc.input_dimensions(), (112, 112));
        assert_eq!(desc.expected_sha256(), &[0xAA; 32]);

        let bad_desc = ModelDescriptor::new(id.clone(), ModelTask::FaceDetection, [0; 32], 0, 112);
        assert_eq!(bad_desc.unwrap_err().code(), ErrorCode::InferenceFailed);

        let inf_err = InferenceError::new(
            InferenceErrorKind::IntegrityCheckFailed,
            id,
            "hash mismatch",
        );
        let core_err: crate::error::Error = inf_err.into();
        assert_eq!(core_err.code(), ErrorCode::InferenceFailed);

        assert!(BoundingBox::new(0.0, 0.0, 10.0, 10.0).is_ok());
        assert!(BoundingBox::new(f32::NAN, 0.0, 10.0, 10.0).is_err());
    }
}
