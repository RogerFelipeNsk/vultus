//! Offline quality-gated capture, ephemeral in-memory enrollment, and 1:1 verification `PoC`
//! pipeline reusing `vultus-core` contracts (`REQ-ENR-002`, `REQ-VER-001`, `REQ-VER-002`,
//! `REQ-VER-003`, `REQ-VER-004`, `REQ-VER-005`, `REQ-POL-001`, `REQ-POL-002`, `REQ-POL-004`,
//! `REQ-TPL-004`, `REQ-TPL-005`, `REQ-PRV-003`, `REQ-PRV-004`, `ADR-0003`, `ADR-0005`).

use core::cell::{Cell, RefCell};
use core::fmt;
use std::collections::BTreeMap;
use std::time::Instant;

use vultus_core::assurance::AssuranceLevel;
use vultus_core::capture::CaptureIssue;
use vultus_core::error::{Error, ErrorCode};
use vultus_core::frame::FrameRef;
use vultus_core::model::{
    FaceDetection, FaceEmbedder, InferenceError, InferenceErrorKind, ModelDescriptor,
};
use vultus_core::policy::{DecisionPolicy, ThresholdPolicy};
use vultus_core::signals::{
    DeviceRiskAssessment, LivenessAssessment, QualityAssessment, QualityGate, Score, SignalOrigin,
    SimilaritySignal, VerificationSignals,
};
use vultus_core::storage::{StorageError, SubjectKey};
use vultus_core::template::{AcceptedCapture, Template, compare};
use vultus_core::verification::{EvidencePolicy, SessionId, VerificationOutcome};

use crate::blazeface::{BlazeFaceScratch, DetectedFace};
use crate::preprocess::Point2f;
use crate::tract_rt::{TractBlazeFaceDetector, TractEdiffiqaQualityAssessor, TractSfaceEmbedder};
use crate::yuv::FrameScratch;

#[cfg(feature = "rt-ort")]
use crate::ort_rt::{OrtBlazeFaceDetector, OrtEdiffiqaQualityAssessor, OrtSfaceEmbedder};

/// Detector interface returning bounding boxes with facial keypoints for aligned quality and
/// embedding extraction.
pub trait KeypointFaceDetector {
    /// Detects faces and their 6 keypoints in upright frame pixel coordinates.
    ///
    /// # Errors
    ///
    /// Returns [`InferenceError`] if frame preprocessing or model inference fails.
    fn detect_faces_with_keypoints(
        &self,
        frame: &FrameRef<'_>,
        frame_scratch: &mut FrameScratch,
        bf_scratch: &mut BlazeFaceScratch,
    ) -> Result<Vec<DetectedFace>, InferenceError>;
}

impl KeypointFaceDetector for TractBlazeFaceDetector {
    fn detect_faces_with_keypoints(
        &self,
        frame: &FrameRef<'_>,
        frame_scratch: &mut FrameScratch,
        bf_scratch: &mut BlazeFaceScratch,
    ) -> Result<Vec<DetectedFace>, InferenceError> {
        self.detect_with_keypoints_with_scratch(frame, frame_scratch, bf_scratch)
    }
}

#[cfg(feature = "rt-ort")]
impl KeypointFaceDetector for OrtBlazeFaceDetector {
    fn detect_faces_with_keypoints(
        &self,
        frame: &FrameRef<'_>,
        frame_scratch: &mut FrameScratch,
        bf_scratch: &mut BlazeFaceScratch,
    ) -> Result<Vec<DetectedFace>, InferenceError> {
        self.detect_with_keypoints_with_scratch(frame, frame_scratch, bf_scratch)
    }
}

/// Quality assessor interface aligned via facial keypoints.
pub trait KeypointQualityAssessor {
    /// Returns metadata and expected SHA-256 digest of the loaded quality model.
    fn descriptor(&self) -> &ModelDescriptor;

    /// Evaluates facial quality for `frame` aligned by `keypoints`.
    ///
    /// # Errors
    ///
    /// Returns [`InferenceError`] if alignment, inference, or score validation fails.
    fn assess_face_quality(
        &self,
        frame: &FrameRef<'_>,
        keypoints: &[Point2f; 6],
        frame_scratch: &mut FrameScratch,
    ) -> Result<QualityAssessment, InferenceError>;
}

impl KeypointQualityAssessor for TractEdiffiqaQualityAssessor {
    fn descriptor(&self) -> &ModelDescriptor {
        vultus_core::model::QualityAssessor::descriptor(self)
    }

    fn assess_face_quality(
        &self,
        frame: &FrameRef<'_>,
        keypoints: &[Point2f; 6],
        frame_scratch: &mut FrameScratch,
    ) -> Result<QualityAssessment, InferenceError> {
        self.assess_with_keypoints_with_scratch(frame, keypoints, frame_scratch)
    }
}

#[cfg(feature = "rt-ort")]
impl KeypointQualityAssessor for OrtEdiffiqaQualityAssessor {
    fn descriptor(&self) -> &ModelDescriptor {
        vultus_core::model::QualityAssessor::descriptor(self)
    }

    fn assess_face_quality(
        &self,
        frame: &FrameRef<'_>,
        keypoints: &[Point2f; 6],
        frame_scratch: &mut FrameScratch,
    ) -> Result<QualityAssessment, InferenceError> {
        self.assess_with_keypoints_with_scratch(frame, keypoints, frame_scratch)
    }
}

/// Face embedder interface aligned via facial keypoints.
pub trait KeypointFaceEmbedder {
    /// Returns metadata and expected SHA-256 digest of the loaded embedding model.
    fn descriptor(&self) -> &ModelDescriptor;

    /// Extracts an embedding vector from `frame` aligned by `keypoints`.
    ///
    /// # Errors
    ///
    /// Returns [`InferenceError`] if alignment or inference fails.
    fn embed_face_with_keypoints(
        &self,
        frame: &FrameRef<'_>,
        keypoints: &[Point2f; 6],
        frame_scratch: &mut FrameScratch,
    ) -> Result<Vec<f32>, InferenceError>;
}

impl KeypointFaceEmbedder for TractSfaceEmbedder {
    fn descriptor(&self) -> &ModelDescriptor {
        vultus_core::model::FaceEmbedder::descriptor(self)
    }

    fn embed_face_with_keypoints(
        &self,
        frame: &FrameRef<'_>,
        keypoints: &[Point2f; 6],
        frame_scratch: &mut FrameScratch,
    ) -> Result<Vec<f32>, InferenceError> {
        self.embed_with_keypoints_with_scratch(frame, keypoints, frame_scratch)
    }
}

#[cfg(feature = "rt-ort")]
impl KeypointFaceEmbedder for OrtSfaceEmbedder {
    fn descriptor(&self) -> &ModelDescriptor {
        vultus_core::model::FaceEmbedder::descriptor(self)
    }

    fn embed_face_with_keypoints(
        &self,
        frame: &FrameRef<'_>,
        keypoints: &[Point2f; 6],
        frame_scratch: &mut FrameScratch,
    ) -> Result<Vec<f32>, InferenceError> {
        self.embed_with_keypoints_with_scratch(frame, keypoints, frame_scratch)
    }
}

/// Internal adapter binding the detected keypoints of an approved capture to `FaceEmbedder`
/// so extraction always goes through `vultus_core::template::Template::extract`.
struct BoundAlignedEmbedder<'a, E: KeypointFaceEmbedder + ?Sized> {
    inner: &'a E,
    keypoints: &'a [Point2f; 6],
    scratch: RefCell<&'a mut FrameScratch>,
}

impl<E: KeypointFaceEmbedder + ?Sized> FaceEmbedder for BoundAlignedEmbedder<'_, E> {
    fn descriptor(&self) -> &ModelDescriptor {
        self.inner.descriptor()
    }

    fn embed(
        &self,
        frame: &FrameRef<'_>,
        _face: Option<&FaceDetection>,
    ) -> Result<Vec<f32>, InferenceError> {
        let mut scratch = self.scratch.try_borrow_mut().map_err(|_| {
            InferenceError::new(
                InferenceErrorKind::RuntimeFailure,
                self.inner.descriptor().id().clone(),
                "empréstimo concorrente inválido de FrameScratch na extração",
            )
        })?;
        self.inner
            .embed_face_with_keypoints(frame, self.keypoints, &mut scratch)
    }
}

/// Opaque test subject identifier used for ephemeral 1:1 association (`REQ-VER-002`).
#[derive(Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct OpaqueSubjectId(String);

/// Redacted `Debug`: the identifier is only reachable through [`OpaqueSubjectId::as_str`] and
/// `Display`, which callers use deliberately.
impl fmt::Debug for OpaqueSubjectId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("OpaqueSubjectId(<redacted>)")
    }
}

impl OpaqueSubjectId {
    /// Creates a validated non-empty [`OpaqueSubjectId`].
    ///
    /// # Errors
    ///
    /// Returns [`ErrorCode::InvalidCaptureState`] if `id` is empty or whitespace-only.
    pub fn new(id: impl Into<String>) -> Result<Self, Error> {
        let id = id.into();
        if id.trim().is_empty() {
            return Err(Error::new(
                ErrorCode::InvalidCaptureState,
                "identificador opaco de sujeito não pode ser vazio",
            ));
        }
        Ok(Self(id))
    }

    /// Returns the opaque identifier string.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// Converts to the stricter [`SubjectKey`] used by template repositories.
    ///
    /// # Errors
    ///
    /// Returns [`StorageError::InvalidIdentity`] if the identifier is outside the repository
    /// identity alphabet or length. [`InMemoryEnrollmentStore`] keeps accepting any non-empty id.
    pub fn to_subject_key(&self) -> Result<SubjectKey, StorageError> {
        SubjectKey::new(self.0.clone())
    }
}

impl fmt::Display for OpaqueSubjectId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// Typed reason a capture failed before template extraction (`REQ-CAP-004`, `REQ-CAP-009`,
/// `REQ-ENR-002`).
#[non_exhaustive]
#[derive(Debug, Clone, PartialEq)]
pub enum CaptureRejection {
    /// No face was detected in the frame.
    NoFaceDetected,
    /// Two or more faces were detected in the frame.
    MultipleFacesDetected(usize),
    /// A single face was detected, but landmarks/geometry were unusable.
    UnusableFace,
    /// Quality model evaluated the detected face, and [`QualityGate`] rejected it.
    QualityBelowGate {
        /// Assessed quality score.
        score: Score,
        /// Configured minimum gate score.
        min_score: Score,
        /// Any structured capture issues attached to the assessment.
        issues: Vec<CaptureIssue>,
    },
    /// Core validation or inference failure (`InvalidFrame`, `FrameMismatch`, `InferenceFailed`, etc.).
    CoreError(Error),
}

impl CaptureRejection {
    /// Returns the stable core [`ErrorCode`] for this rejection.
    #[must_use]
    pub const fn error_code(&self) -> ErrorCode {
        match self {
            Self::NoFaceDetected
            | Self::MultipleFacesDetected(_)
            | Self::UnusableFace
            | Self::QualityBelowGate { .. } => ErrorCode::CaptureQualityFailed,
            Self::CoreError(err) => err.code(),
        }
    }

    /// Returns a safe user-facing guidance hint (`None` for internal/model errors per `REQ-CAP-009`).
    #[must_use]
    pub const fn actionable_hint(&self) -> Option<&'static str> {
        match self {
            Self::NoFaceDetected => {
                Some("Nenhum rosto detectado; centralize um único rosto iluminado na captura.")
            }
            Self::MultipleFacesDetected(_) => {
                Some("Múltiplos rostos detectados; mantenha apenas um rosto visível na captura.")
            }
            Self::UnusableFace | Self::QualityBelowGate { .. } => {
                ErrorCode::CaptureQualityFailed.actionable_hint()
            }
            Self::CoreError(err) => err.actionable_hint(),
        }
    }

    /// Maps detection/geometry rejections to their [`CaptureIssue`] (`None` when rejected solely
    /// by quality score or internal core error).
    #[must_use]
    pub const fn capture_issue(&self) -> Option<CaptureIssue> {
        match self {
            Self::NoFaceDetected | Self::UnusableFace => Some(CaptureIssue::FaceOutOfFrame),
            Self::MultipleFacesDetected(_) => Some(CaptureIssue::MultipleFaces),
            Self::QualityBelowGate { .. } | Self::CoreError(_) => None,
        }
    }
}

impl fmt::Display for CaptureRejection {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NoFaceDetected => f.write_str("nenhum rosto detectado"),
            Self::MultipleFacesDetected(n) => write!(f, "{n} rostos detectados (esperado 1)"),
            Self::UnusableFace => f.write_str("geometria facial detectada inutilizável"),
            Self::QualityBelowGate {
                score, min_score, ..
            } => write!(
                f,
                "qualidade {:.4} abaixo do gate {:.4}",
                score.value(),
                min_score.value()
            ),
            Self::CoreError(err) => write!(f, "{err}"),
        }
    }
}

/// Errors returned by [`InMemoryEnrollmentStore`] operations (`REQ-ENR-005`, `REQ-ENR-006`,
/// `REQ-VER-002`, `REQ-VER-005`).
#[non_exhaustive]
#[derive(Debug, Clone, PartialEq)]
pub enum StoreError {
    /// Subject already enrolled; silent overwrite is refused (`ADR-0005`).
    AlreadyEnrolled(OpaqueSubjectId),
    /// Subject is not enrolled; 1:N fallback search is forbidden (`REQ-VER-005`).
    UnknownIdentity(OpaqueSubjectId),
    /// Capture failed detection or quality gate before template extraction.
    CaptureRejected(CaptureRejection),
    /// Core contract error (`ModelMismatch`, `DimensionMismatch`, `TemplateFormatError`, etc.).
    CoreError(Error),
}

impl fmt::Display for StoreError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::AlreadyEnrolled(id) => {
                write!(
                    f,
                    "sujeito `{id}` já cadastrado; substituição silenciosa recusada"
                )
            }
            Self::UnknownIdentity(id) => write!(f, "identidade desconhecida `{id}`"),
            Self::CaptureRejected(rej) => write!(f, "captura rejeitada: {rej}"),
            Self::CoreError(err) => write!(f, "{err}"),
        }
    }
}

/// Experimental biometric comparison outcome separated from policy/liveness/risk authorization
/// (`REQ-POL-001`, `REQ-POL-004`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ComparisonMatchResult {
    /// Experimental `PoC` similarity `>= policy.approval_floor().min_similarity()`.
    Match,
    /// Experimental `PoC` similarity within `[inconclusive_similarity_floor, min_similarity)`.
    InconclusiveBand,
    /// Experimental `PoC` similarity below lower bound.
    NonMatch,
}

/// Stage latencies measured in microseconds for a single capture evaluation (`REQ-PRF-003`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct StageTimingsUs {
    /// Face detection stage duration in microseconds.
    pub detect_us: u64,
    /// Quality inference stage duration in microseconds.
    pub quality_us: u64,
    /// Face alignment + embedding inference stage duration in microseconds.
    pub align_and_embed_us: u64,
    /// 1:1 template decode + cosine comparison duration in microseconds.
    pub compare_us: u64,
    /// Core policy evaluation duration in microseconds.
    pub policy_us: u64,
    /// End-to-end verification duration in microseconds.
    pub total_us: u64,
}

/// Structured result of an offline 1:1 verification attempt separating experimental comparison
/// from core authentication authorization (`REQ-VER-003`, `REQ-VER-004`, `REQ-POL-001`,
/// `ADR-0003`).
#[derive(Debug, PartialEq)]
pub struct VerificationReport {
    /// Declared opaque identity queried 1:1.
    pub subject_id: OpaqueSubjectId,
    /// Real facial quality assessment from the probe capture.
    pub quality: QualityAssessment,
    /// Cosine similarity signal computed by `vultus_core::template::compare`.
    pub similarity: SimilaritySignal,
    /// Experimental biometric match classification (NOT an authentication decision).
    pub comparison: ComparisonMatchResult,
    /// Core [`VerificationOutcome`] enforcing signal separation, assurance level, and floors.
    pub outcome: VerificationOutcome,
    /// Whether a PAD/liveness signal was supplied (`false` in host `PoC` without PAD model).
    pub liveness_present: bool,
    /// Whether a device risk signal was supplied (`false` in host `PoC` without mobile attestation).
    pub device_risk_present: bool,
    /// Measured per-stage timings in microseconds.
    pub timings_us: StageTimingsUs,
}

/// Successful quality-gated extraction output for a single capture.
#[derive(Clone, PartialEq)]
pub struct ExtractedCapture {
    /// Quality assessment produced by the quality model.
    pub quality: QualityAssessment,
    /// Proof of quality gate approval bound to the exact frame.
    pub accepted_capture: AcceptedCapture,
    /// Extracted versioned biometric template (no selfie bytes retained).
    pub template: Template,
    /// Detection stage duration in microseconds.
    pub detect_us: u64,
    /// Quality stage duration in microseconds.
    pub quality_us: u64,
    /// Alignment + embedding stage duration in microseconds.
    pub align_and_embed_us: u64,
}

impl fmt::Debug for ExtractedCapture {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ExtractedCapture")
            .field("quality_score", &self.quality.score())
            .field("timestamp_ns", &self.accepted_capture.timestamp_ns())
            .field("model", self.template.model())
            .field("dimension", &self.template.dimension())
            .field("detect_us", &self.detect_us)
            .field("quality_us", &self.quality_us)
            .field("align_and_embed_us", &self.align_and_embed_us)
            .finish()
    }
}

/// Evaluates detection, single usable face, quality assessment, [`QualityGate`], and
/// [`AcceptedCapture`] BEFORE calling [`Template::extract`] on the exact same `frame`
/// (`REQ-ENR-002`, `REQ-TPL-005`).
///
/// The embedder is never invoked if detection fails, finds 0 or >1 faces, finds unusable landmarks,
/// if quality evaluation fails or emits a non-finite score, or if [`AcceptedCapture::try_new`]
/// rejects the capture.
///
/// # Errors
///
/// Returns [`CaptureRejection`] describing the stage and reason without leaking sensitive internals.
pub fn evaluate_capture_and_extract<D, Q, E>(
    detector: &D,
    quality_assessor: &Q,
    embedder: &E,
    frame: &FrameRef<'_>,
    gate: &QualityGate,
) -> Result<ExtractedCapture, CaptureRejection>
where
    D: KeypointFaceDetector + ?Sized,
    Q: KeypointQualityAssessor + ?Sized,
    E: KeypointFaceEmbedder + ?Sized,
{
    let mut frame_scratch = FrameScratch::new();
    let mut bf_scratch = BlazeFaceScratch::new();

    let t_det = Instant::now();
    let faces = detector
        .detect_faces_with_keypoints(frame, &mut frame_scratch, &mut bf_scratch)
        .map_err(|e| CaptureRejection::CoreError(e.into()))?;
    let detect_us = elapsed_us(t_det);

    if faces.is_empty() {
        return Err(CaptureRejection::NoFaceDetected);
    }
    if faces.len() > 1 {
        return Err(CaptureRejection::MultipleFacesDetected(faces.len()));
    }
    let Some(face) = faces.first() else {
        return Err(CaptureRejection::NoFaceDetected);
    };
    if !is_usable_face(face) {
        return Err(CaptureRejection::UnusableFace);
    }

    let t_q = Instant::now();
    let quality = quality_assessor
        .assess_face_quality(frame, &face.keypoints, &mut frame_scratch)
        .map_err(|e| CaptureRejection::CoreError(e.into()))?;
    let quality_us = elapsed_us(t_q);

    let Ok(accepted_capture) = AcceptedCapture::try_new(quality.clone(), frame, gate) else {
        return Err(CaptureRejection::QualityBelowGate {
            score: quality.score(),
            min_score: gate.min_score(),
            issues: quality.issues().to_vec(),
        });
    };

    let t_emb = Instant::now();
    let bound_embedder = BoundAlignedEmbedder {
        inner: embedder,
        keypoints: &face.keypoints,
        scratch: RefCell::new(&mut frame_scratch),
    };
    let template = Template::extract(
        &accepted_capture,
        &bound_embedder,
        frame,
        Some(&face.detection),
    )
    .map_err(CaptureRejection::CoreError)?;
    let align_and_embed_us = elapsed_us(t_emb);

    Ok(ExtractedCapture {
        quality,
        accepted_capture,
        template,
        detect_us,
        quality_us,
        align_and_embed_us,
    })
}

fn is_usable_face(face: &DetectedFace) -> bool {
    let b = face.detection.bbox();
    if !b.x().is_finite()
        || !b.y().is_finite()
        || !b.width().is_finite()
        || !b.height().is_finite()
        || b.width() <= 0.0
        || b.height() <= 0.0
    {
        return false;
    }

    for kp in &face.keypoints {
        if !kp.x.is_finite() || !kp.y.is_finite() {
            return false;
        }
    }

    // Require distinct eye landmarks so Umeyama similarity estimation is well-conditioned.
    let horiz_span = face.keypoints[0].x - face.keypoints[1].x;
    let vert_span = face.keypoints[0].y - face.keypoints[1].y;
    horiz_span.hypot(vert_span) >= 1.0
}

fn elapsed_us(start: Instant) -> u64 {
    u64::try_from(start.elapsed().as_micros()).unwrap_or(u64::MAX)
}

/// Ephemeral in-memory biometric enrollment store keyed by [`OpaqueSubjectId`] (`REQ-VER-001`,
/// `REQ-VER-002`, `REQ-VER-005`, `REQ-TPL-004`, `REQ-TPL-005`, `ADR-0005`).
///
/// Stores only encoded versioned binary templates (`VLTT` v1) in RAM: never persists selfies,
/// frames, embeddings, or dumps to disk, never permits 1:N search, and refuses silent overwrites.
#[derive(Default)]
pub struct InMemoryEnrollmentStore {
    encoded_templates: BTreeMap<OpaqueSubjectId, Vec<u8>>,
    comparisons_executed: Cell<usize>,
}

impl fmt::Debug for InMemoryEnrollmentStore {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("InMemoryEnrollmentStore")
            .field("enrolled_count", &self.encoded_templates.len())
            .field("comparisons_executed", &self.comparisons_executed.get())
            .finish()
    }
}

impl InMemoryEnrollmentStore {
    /// Creates an empty ephemeral in-memory enrollment store.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            encoded_templates: BTreeMap::new(),
            comparisons_executed: Cell::new(0),
        }
    }

    /// Returns the number of enrolled opaque subjects.
    #[must_use]
    pub fn len(&self) -> usize {
        self.encoded_templates.len()
    }

    /// Returns `true` if no subjects are enrolled.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.encoded_templates.is_empty()
    }

    /// Returns `true` if `subject_id` is currently enrolled.
    #[must_use]
    pub fn contains(&self, subject_id: &OpaqueSubjectId) -> bool {
        self.encoded_templates.contains_key(subject_id)
    }

    /// Returns the total number of 1:1 `compare` operations executed against this store.
    #[must_use]
    pub fn comparisons_executed(&self) -> usize {
        self.comparisons_executed.get()
    }

    /// Enrolls `subject_id` from a live `frame` after passing detection, quality gate, and
    /// `AcceptedCapture` (`REQ-ENR-002`, `REQ-TPL-004`).
    ///
    /// Refuses silent overwrite if `subject_id` is already enrolled (`ADR-0005`), validates
    /// `Template::encode`/`decode` round-trip in memory, and preserves existing state on error.
    ///
    /// # Errors
    ///
    /// Returns [`StoreError::AlreadyEnrolled`], [`StoreError::CaptureRejected`], or
    /// [`StoreError::CoreError`].
    pub fn enroll<D, Q, E>(
        &mut self,
        subject_id: OpaqueSubjectId,
        detector: &D,
        quality_assessor: &Q,
        embedder: &E,
        frame: &FrameRef<'_>,
        gate: &QualityGate,
    ) -> Result<QualityAssessment, StoreError>
    where
        D: KeypointFaceDetector + ?Sized,
        Q: KeypointQualityAssessor + ?Sized,
        E: KeypointFaceEmbedder + ?Sized,
    {
        if self.encoded_templates.contains_key(&subject_id) {
            return Err(StoreError::AlreadyEnrolled(subject_id));
        }

        let extracted =
            evaluate_capture_and_extract(detector, quality_assessor, embedder, frame, gate)
                .map_err(StoreError::CaptureRejected)?;

        let encoded = extracted.template.encode().map_err(StoreError::CoreError)?;
        let _decoded = Template::decode(&encoded).map_err(StoreError::CoreError)?;
        self.encoded_templates.insert(subject_id, encoded);
        Ok(extracted.quality)
    }

    /// Inserts an already-encoded binary template after validating [`Template::decode`] and
    /// refusing silent overwrite.
    ///
    /// Useful for negative tests with truncated, trailing, or model-incompatible templates while
    /// preserving any existing enrolled records.
    ///
    /// # Errors
    ///
    /// Returns [`StoreError::AlreadyEnrolled`] or [`StoreError::CoreError`] (`TemplateFormatError`).
    #[cfg(test)]
    fn enroll_encoded(
        &mut self,
        subject_id: OpaqueSubjectId,
        encoded_template: Vec<u8>,
    ) -> Result<(), StoreError> {
        if self.encoded_templates.contains_key(&subject_id) {
            return Err(StoreError::AlreadyEnrolled(subject_id));
        }
        let _decoded = Template::decode(&encoded_template).map_err(StoreError::CoreError)?;
        self.encoded_templates.insert(subject_id, encoded_template);
        Ok(())
    }

    /// Executes strict 1:1 verification against the template registered for `subject_id` using the
    /// real host `PoC` pipeline (`liveness = None`, `device_risk = None`,
    /// `AssuranceLevel::OfflineUnattested`).
    ///
    /// Unknown identities fail immediately with [`StoreError::UnknownIdentity`] and perform zero
    /// template comparisons.
    ///
    /// # Errors
    ///
    /// Returns [`StoreError::UnknownIdentity`], [`StoreError::CaptureRejected`], or
    /// [`StoreError::CoreError`].
    #[allow(clippy::too_many_arguments)]
    pub fn verify_1to1<D, Q, E>(
        &self,
        subject_id: OpaqueSubjectId,
        detector: &D,
        quality_assessor: &Q,
        embedder: &E,
        frame: &FrameRef<'_>,
        policy: &ThresholdPolicy,
        session_id: SessionId,
        evidence_policy: &EvidencePolicy,
    ) -> Result<VerificationReport, StoreError>
    where
        D: KeypointFaceDetector + ?Sized,
        Q: KeypointQualityAssessor + ?Sized,
        E: KeypointFaceEmbedder + ?Sized,
    {
        self.verify_1to1_with_optional_context(
            subject_id,
            detector,
            quality_assessor,
            embedder,
            frame,
            policy,
            AssuranceLevel::OfflineUnattested,
            None,
            None,
            session_id,
            *evidence_policy,
        )
    }

    /// Internal implementation shared by the public offline-only verification operation.
    #[allow(clippy::too_many_arguments)]
    fn verify_1to1_with_optional_context<D, Q, E>(
        &self,
        subject_id: OpaqueSubjectId,
        detector: &D,
        quality_assessor: &Q,
        embedder: &E,
        frame: &FrameRef<'_>,
        policy: &ThresholdPolicy,
        assurance: AssuranceLevel,
        liveness: Option<LivenessAssessment>,
        device_risk: Option<DeviceRiskAssessment>,
        session_id: SessionId,
        evidence_policy: EvidencePolicy,
    ) -> Result<VerificationReport, StoreError>
    where
        D: KeypointFaceDetector + ?Sized,
        Q: KeypointQualityAssessor + ?Sized,
        E: KeypointFaceEmbedder + ?Sized,
    {
        let t_total = Instant::now();
        let Some(enrolled_bytes) = self.encoded_templates.get(&subject_id) else {
            return Err(StoreError::UnknownIdentity(subject_id));
        };

        verify_against_enrolled(
            subject_id,
            || Template::decode(enrolled_bytes).map_err(StoreError::CoreError),
            &self.comparisons_executed,
            detector,
            quality_assessor,
            embedder,
            frame,
            policy,
            assurance,
            liveness,
            device_risk,
            session_id,
            evidence_policy,
            t_total,
        )
    }
}

/// Shared 1:1 verification core used by [`InMemoryEnrollmentStore`] and the repository-backed
/// service: capture gate, extraction, comparison, signal separation and core policy.
///
/// `load_enrolled` runs after the probe capture passed the gate (same ordering as `T10`).
#[allow(clippy::too_many_arguments)]
pub(crate) fn verify_against_enrolled<D, Q, E>(
    subject_id: OpaqueSubjectId,
    load_enrolled: impl FnOnce() -> Result<Template, StoreError>,
    comparisons_executed: &Cell<usize>,
    detector: &D,
    quality_assessor: &Q,
    embedder: &E,
    frame: &FrameRef<'_>,
    policy: &ThresholdPolicy,
    assurance: AssuranceLevel,
    liveness: Option<LivenessAssessment>,
    device_risk: Option<DeviceRiskAssessment>,
    session_id: SessionId,
    evidence_policy: EvidencePolicy,
    t_total: Instant,
) -> Result<VerificationReport, StoreError>
where
    D: KeypointFaceDetector + ?Sized,
    Q: KeypointQualityAssessor + ?Sized,
    E: KeypointFaceEmbedder + ?Sized,
{
    let gate = policy.approval_floor().quality();
    let extracted =
        evaluate_capture_and_extract(detector, quality_assessor, embedder, frame, &gate)
            .map_err(StoreError::CaptureRejected)?;

    let t_cmp = Instant::now();
    let enrolled_tpl = load_enrolled()?;
    comparisons_executed.set(comparisons_executed.get().saturating_add(1));
    let similarity = compare(&enrolled_tpl, &extracted.template).map_err(StoreError::CoreError)?;
    let compare_us = elapsed_us(t_cmp);

    let comparison = classify_similarity(similarity.value(), policy);
    let sim_signal = SimilaritySignal::new(
        similarity,
        SignalOrigin::Model(embedder.descriptor().id().clone()),
    );
    let liveness_present = liveness.is_some();
    let device_risk_present = device_risk.is_some();
    let signals = VerificationSignals::new(
        extracted.quality.clone(),
        Some(sim_signal.clone()),
        liveness,
        device_risk,
    );

    let t_pol = Instant::now();
    let outcome =
        VerificationOutcome::evaluate(policy, &signals, assurance, session_id, &evidence_policy);
    let policy_us = elapsed_us(t_pol);

    Ok(VerificationReport {
        subject_id,
        quality: extracted.quality,
        similarity: sim_signal,
        comparison,
        outcome,
        liveness_present,
        device_risk_present,
        timings_us: StageTimingsUs {
            detect_us: extracted.detect_us,
            quality_us: extracted.quality_us,
            align_and_embed_us: extracted.align_and_embed_us,
            compare_us,
            policy_us,
            total_us: elapsed_us(t_total),
        },
    })
}

fn classify_similarity(sim: f32, policy: &ThresholdPolicy) -> ComparisonMatchResult {
    if sim >= policy.approval_floor().min_similarity().value() {
        ComparisonMatchResult::Match
    } else if let Some(floor) = policy.config().inconclusive_similarity_floor
        && sim >= floor.value()
    {
        ComparisonMatchResult::InconclusiveBand
    } else {
        ComparisonMatchResult::NonMatch
    }
}

#[cfg(test)]
mod tests {
    use super::{CaptureRejection, InMemoryEnrollmentStore, OpaqueSubjectId, StoreError};
    use vultus_core::error::ErrorCode;
    use vultus_core::frame::{FrameRef, PixelFormat, Rotation};
    use vultus_core::model::ModelId;
    use vultus_core::signals::{QualityAssessment, QualityGate, Score, SignalOrigin};
    use vultus_core::template::{AcceptedCapture, Template};

    #[test]
    fn store_refuses_silent_overwrite_and_corrupted_templates_without_1_to_n_leak() {
        let mut store = InMemoryEnrollmentStore::new();
        let s1 = OpaqueSubjectId::new("subj-01").unwrap();
        let s_unknown = OpaqueSubjectId::new("subj-missing").unwrap();

        let buf = [0_u8; 4 * 4 * 3];
        let frame =
            FrameRef::from_contiguous(4, 4, PixelFormat::Rgb8, &buf, Rotation::Deg0, 1).unwrap();
        let gate = QualityGate::new(Score::new(0.7).unwrap());
        let cap = AcceptedCapture::try_new(
            QualityAssessment::new(Score::new(0.9).unwrap(), vec![], SignalOrigin::Heuristic),
            &frame,
            &gate,
        )
        .unwrap();
        let model = ModelId::new("stub", "1.0.0").unwrap();
        let tpl = Template::from_accepted_capture(&cap, model, vec![0.6, 0.8]).unwrap();
        let encoded = tpl.encode().unwrap();

        store.enroll_encoded(s1.clone(), encoded.clone()).unwrap();
        assert_eq!(store.len(), 1);
        assert!(store.contains(&s1));
        assert!(!store.contains(&s_unknown));

        // Silent overwrite refused
        let dup_err = store
            .enroll_encoded(s1.clone(), encoded.clone())
            .unwrap_err();
        assert_eq!(dup_err, StoreError::AlreadyEnrolled(s1.clone()));

        // Truncated template rejected preserving existing store state
        let s2 = OpaqueSubjectId::new("subj-02").unwrap();
        let trunc_err = store
            .enroll_encoded(
                s2.clone(),
                encoded.get(..encoded.len() - 1).unwrap().to_vec(),
            )
            .unwrap_err();
        assert!(matches!(
            trunc_err,
            StoreError::CoreError(ref e) if e.code() == ErrorCode::TemplateFormatError
        ));
        assert_eq!(store.len(), 1);
        assert!(!store.contains(&s2));

        // Safe Debug output does not contain VLTT magic or raw floats
        let dbg_str = format!("{store:?}");
        assert!(!dbg_str.contains("VLTT"));
        assert!(!dbg_str.contains("0.6"));
        assert_eq!(store.comparisons_executed(), 0);

        // Hints remain safe on CaptureRejection
        assert!(CaptureRejection::NoFaceDetected.actionable_hint().is_some());
        assert!(
            CaptureRejection::MultipleFacesDetected(2)
                .actionable_hint()
                .is_some()
        );
    }
}
