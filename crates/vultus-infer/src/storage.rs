//! Consumer-plane enrollment and 1:1 verification over a replaceable
//! [`TemplateRepository`] (`REQ-TPL-001`, `REQ-TPL-002`, `REQ-TPL-004`, `REQ-TPL-005`,
//! `REQ-VER-002`, `REQ-VER-005`, `REQ-ENR-004`, `REQ-ENR-005`, `REQ-ENR-006`, `REQ-LCY-001`,
//! `REQ-LCY-002`, `REQ-LCY-004`, `ADR-0005`).
//!
//! # Trust boundary
//!
//! [`RepositoryEnrollmentService`] is the *consumer* of the repository contract defined in
//! [`vultus_core::storage`]. It accepts only frames and an [`OpaqueSubjectId`]. It has no entry
//! point taking bytes, [`vultus_core::template::Template`]s, liveness/risk context or an
//! approval flag: templates are produced exclusively by
//! [`evaluate_capture_and_extract`] and the fixed offline context of `T10`
//! ([`AssuranceLevel::OfflineUnattested`], no PAD, no device risk) is reused through the same
//! verification core as [`crate::pipeline::InMemoryEnrollmentStore`], which is unchanged.
//! The repository adapter is trusted and handled only by the integrator who constructs it.
//!
//! The service revalidates what the adapter returns (structure, homogeneity, identity label
//! equal to the requested key) before any comparison. It cannot detect a trusted adapter that
//! consistently relabels a valid record under another identity: authenticated binding of the
//! template to the subject belongs to a future encrypted persistent adapter.
//!
//! # Authorization
//!
//! [`RepositoryEnrollmentService::delete_subject`] performs no authorization and neither does a
//! subsequent [`RepositoryEnrollmentService::enroll`]. The application must authorize who may
//! delete a subject and must decide explicitly whether to enroll the identity again. Enrolling an
//! existing identity fails with [`StorageError::AlreadyExists`]; there is no overwrite.
//!
//! # 1:1 comparison policy and limits
//!
//! A batch enrollment stores up to [`MAX_BATCH_TEMPLATES`] templates of the same model and
//! dimension atomically (prototype limit). Verification compares the probe with the stored
//! template using the cosine comparison of `vultus_core::template::compare` and the core policy.
//! **A record with more than one template cannot be verified in this version**:
//! [`RepositoryError::UnsupportedTemplateCount`] is returned before any capture or comparison.
//! No aggregation (max, mean, any-of) is defined. A stored model or dimension that differs from
//! the probe embedder fails with `ModelMismatch` / `DimensionMismatch`, never with an approval.
//!
//! # Untrusted free text
//!
//! Messages of detectors, quality assessors, embedders and lower layers are treated as untrusted.
//! At the service boundary [`RepositoryError`] keeps the stable `ErrorCode` and replaces the free
//! text by a fixed message, including `source()` chains. The legacy free functions of
//! [`crate::pipeline`] (`evaluate_capture_and_extract`, `InMemoryEnrollmentStore`) are unchanged
//! and keep returning the original text.
//!
//! # Memory
//!
//! RAM only; see [`vultus_core::storage`] for the limits of in-memory disposal.
//!
//! # Example
//!
//! ```
//! use vultus_core::assurance::AssuranceLevel;
//! use vultus_core::frame::{FrameRef, PixelFormat, Rotation};
//! use vultus_core::model::{
//!     BoundingBox, FaceDetection, InferenceError, ModelDescriptor, ModelId, ModelTask,
//! };
//! use vultus_core::policy::{DecisionPolicy, PolicyId, ThresholdPolicy};
//! use vultus_core::signals::{QualityAssessment, Score, SignalOrigin};
//! use vultus_core::storage::InMemoryTemplateRepository;
//! use vultus_core::verification::{EvidencePolicy, SessionId};
//! use vultus_infer::blazeface::{BlazeFaceScratch, DetectedFace};
//! use vultus_infer::pipeline::{
//!     KeypointFaceDetector, KeypointFaceEmbedder, KeypointQualityAssessor, OpaqueSubjectId,
//! };
//! use vultus_infer::preprocess::Point2f;
//! use vultus_infer::storage::RepositoryEnrollmentService;
//! use vultus_infer::yuv::FrameScratch;
//!
//! // Synthetic stand-ins for the real models (no weights, no biometric data).
//! struct Det;
//! impl KeypointFaceDetector for Det {
//!     fn detect_faces_with_keypoints(
//!         &self, _: &FrameRef<'_>, _: &mut FrameScratch, _: &mut BlazeFaceScratch,
//!     ) -> Result<Vec<DetectedFace>, InferenceError> {
//!         let bbox = BoundingBox::new(1.0, 1.0, 8.0, 8.0).unwrap();
//!         let p = |x, y| Point2f { x, y };
//!         Ok(vec![DetectedFace {
//!             detection: FaceDetection::new(bbox, Score::new(0.99).unwrap(), SignalOrigin::Heuristic),
//!             keypoints: [p(3., 3.), p(6., 3.), p(4., 5.), p(4., 7.), p(2., 4.), p(7., 4.)],
//!         }])
//!     }
//! }
//! struct Qual(ModelDescriptor);
//! impl KeypointQualityAssessor for Qual {
//!     fn descriptor(&self) -> &ModelDescriptor { &self.0 }
//!     fn assess_face_quality(
//!         &self, _: &FrameRef<'_>, _: &[Point2f; 6], _: &mut FrameScratch,
//!     ) -> Result<QualityAssessment, InferenceError> {
//!         Ok(QualityAssessment::new(Score::new(0.9).unwrap(), vec![], SignalOrigin::Heuristic))
//!     }
//! }
//! struct Emb(ModelDescriptor);
//! impl KeypointFaceEmbedder for Emb {
//!     fn descriptor(&self) -> &ModelDescriptor { &self.0 }
//!     fn embed_face_with_keypoints(
//!         &self, f: &FrameRef<'_>, _: &[Point2f; 6], _: &mut FrameScratch,
//!     ) -> Result<Vec<f32>, InferenceError> {
//!         // Synthetic: the frame timestamp selects the "person".
//!         let angle = f.timestamp_ns() as f32 * 0.5;
//!         Ok(vec![angle.cos(), angle.sin()])
//!     }
//! }
//!
//! let d = |name: &str, task| {
//!     ModelDescriptor::new(ModelId::new(name, "1.0.0").unwrap(), task, [0; 32], 112, 112).unwrap()
//! };
//! let (qual, emb) = (
//!     Qual(d("synthetic-quality", ModelTask::QualityAssessment)),
//!     Emb(d("synthetic-embedder", ModelTask::FaceEmbedding)),
//! );
//! let policy = ThresholdPolicy::placeholder_defaults(PolicyId::new("example", "0.1.0").unwrap());
//! let gate = policy.approval_floor().quality();
//! let pixels = [0_u8; 4 * 4 * 3];
//! let frame = |ts| FrameRef::from_contiguous(4, 4, PixelFormat::Rgb8, &pixels, Rotation::Deg0, ts).unwrap();
//!
//! // Any TemplateRepository can be plugged in; the reference one is volatile.
//! let service = RepositoryEnrollmentService::new(InMemoryTemplateRepository::new());
//! let alice = OpaqueSubjectId::new("subject-a").unwrap();
//!
//! service.enroll(&alice, &Det, &qual, &emb, &frame(1), &gate).unwrap();
//! let report = service
//!     .verify_1to1(&alice, &Det, &qual, &emb, &frame(1), &policy,
//!                  SessionId::new("session-1").unwrap(), &EvidencePolicy::default())
//!     .unwrap();
//! // Offline without PAD/risk is never an approval (REQ-POL-001).
//! assert_eq!(report.outcome.assurance(), AssuranceLevel::OfflineUnattested);
//! assert!(!report.outcome.decision().is_approved());
//!
//! // The application, not the SDK, authorizes deletion and any later re-enrollment.
//! assert_eq!(service.delete_subject(&alice).unwrap().removed(), 1);
//! ```

use core::cell::Cell;
use core::fmt;
use std::time::Instant;

use vultus_core::assurance::AssuranceLevel;
use vultus_core::error::Error;
use vultus_core::frame::FrameRef;
use vultus_core::policy::ThresholdPolicy;
use vultus_core::signals::{QualityAssessment, QualityGate};
use vultus_core::storage::{
    DeletionReceipt, MAX_BATCH_TEMPLATES, StorageError, TemplateBatch, TemplateRepository,
    read_checked,
};
use vultus_core::template::Template;
use vultus_core::verification::{EvidencePolicy, SessionId};

use crate::pipeline::{
    CaptureRejection, KeypointFaceDetector, KeypointFaceEmbedder, KeypointQualityAssessor,
    OpaqueSubjectId, StoreError, VerificationReport, evaluate_capture_and_extract,
    verify_against_enrolled,
};

/// Errors of [`RepositoryEnrollmentService`]. Never carries identities, bytes or vectors.
#[non_exhaustive]
#[derive(Debug, Clone, PartialEq)]
pub enum RepositoryError {
    /// Typed repository or identity failure (not found, already exists, adapter failure, ...).
    Storage(StorageError),
    /// A capture failed detection or the quality gate before template extraction.
    CaptureRejected(CaptureRejection),
    /// Core contract failure (`ModelMismatch`, `DimensionMismatch`, `TemplateFormatError`, ...).
    CoreError(Error),
    /// The identity holds several templates; 1:1 verification of such records is not supported
    /// in this version and no aggregation is invented.
    UnsupportedTemplateCount {
        /// Number of templates stored for the identity.
        count: usize,
    },
}

impl fmt::Display for RepositoryError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Storage(e) => write!(f, "armazenamento: {e}"),
            Self::CaptureRejected(r) => write!(f, "captura rejeitada: {r}"),
            Self::CoreError(e) => write!(f, "{e}"),
            Self::UnsupportedTemplateCount { count } => write!(
                f,
                "verificação 1:1 não suporta identidade com {count} templates nesta versão"
            ),
        }
    }
}

impl std::error::Error for RepositoryError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Storage(e) => Some(e),
            Self::CoreError(e) => Some(e),
            Self::CaptureRejected(_) | Self::UnsupportedTemplateCount { .. } => None,
        }
    }
}

impl From<StorageError> for RepositoryError {
    fn from(e: StorageError) -> Self {
        Self::Storage(e)
    }
}

/// Keeps the stable [`vultus_core::error::ErrorCode`] and drops the free text. Messages produced
/// by detectors, assessors and extractors (or by lower layers) are untrusted and may carry
/// sensitive content, so they never cross the service boundary.
fn scrub_error(e: &Error) -> Error {
    Error::new(e.code(), "detalhe omitido por privacidade")
}

fn scrub_rejection(r: CaptureRejection) -> CaptureRejection {
    match r {
        CaptureRejection::CoreError(e) => CaptureRejection::CoreError(scrub_error(&e)),
        other => other,
    }
}

fn from_store_error(e: StoreError) -> RepositoryError {
    match e {
        StoreError::CaptureRejected(r) => RepositoryError::CaptureRejected(scrub_rejection(r)),
        StoreError::CoreError(e) => RepositoryError::CoreError(scrub_error(&e)),
        StoreError::AlreadyEnrolled(_) => RepositoryError::Storage(StorageError::AlreadyExists),
        StoreError::UnknownIdentity(_) => RepositoryError::Storage(StorageError::NotFound),
    }
}

/// Enrollment and offline 1:1 verification over any [`TemplateRepository`].
///
/// See the module documentation for the trust boundary, authorization and comparison policy.
pub struct RepositoryEnrollmentService<R: TemplateRepository> {
    repository: R,
    comparisons_executed: Cell<usize>,
}

impl<R: TemplateRepository> fmt::Debug for RepositoryEnrollmentService<R> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RepositoryEnrollmentService")
            .field("comparisons_executed", &self.comparisons_executed.get())
            .finish_non_exhaustive()
    }
}

impl<R: TemplateRepository> RepositoryEnrollmentService<R> {
    /// Creates a service over `repository`. The adapter is trusted by the caller.
    #[must_use]
    pub const fn new(repository: R) -> Self {
        Self {
            repository,
            comparisons_executed: Cell::new(0),
        }
    }

    /// Returns how many 1:1 template comparisons this service executed.
    #[must_use]
    pub fn comparisons_executed(&self) -> usize {
        self.comparisons_executed.get()
    }

    /// Enrolls `subject` from one live `frame` (batch of one template).
    ///
    /// # Errors
    ///
    /// [`RepositoryError::Storage`] (including `AlreadyExists`, `InvalidIdentity`),
    /// [`RepositoryError::CaptureRejected`] or [`RepositoryError::CoreError`].
    pub fn enroll<D, Q, E>(
        &self,
        subject: &OpaqueSubjectId,
        detector: &D,
        quality_assessor: &Q,
        embedder: &E,
        frame: &FrameRef<'_>,
        gate: &QualityGate,
    ) -> Result<QualityAssessment, RepositoryError>
    where
        D: KeypointFaceDetector + ?Sized,
        Q: KeypointQualityAssessor + ?Sized,
        E: KeypointFaceEmbedder + ?Sized,
    {
        let mut qualities = self.enroll_batch(
            subject,
            detector,
            quality_assessor,
            embedder,
            core::slice::from_ref(frame),
            gate,
        )?;
        qualities
            .pop()
            .ok_or(RepositoryError::Storage(StorageError::EmptyBatch))
    }

    /// Enrolls `subject` from `1..=`[`MAX_BATCH_TEMPLATES`] frames in one atomic creation.
    ///
    /// Every frame passes the capture gate and extraction first. If any frame is rejected, or the
    /// repository fails, nothing is stored.
    ///
    /// # Errors
    ///
    /// [`RepositoryError::Storage`] (`EmptyBatch`, `BatchTooLarge`, `AlreadyExists`,
    /// `InvalidIdentity`, `WriteFailed`, ...), [`RepositoryError::CaptureRejected`] or
    /// [`RepositoryError::CoreError`].
    pub fn enroll_batch<D, Q, E>(
        &self,
        subject: &OpaqueSubjectId,
        detector: &D,
        quality_assessor: &Q,
        embedder: &E,
        frames: &[FrameRef<'_>],
        gate: &QualityGate,
    ) -> Result<Vec<QualityAssessment>, RepositoryError>
    where
        D: KeypointFaceDetector + ?Sized,
        Q: KeypointQualityAssessor + ?Sized,
        E: KeypointFaceEmbedder + ?Sized,
    {
        let key = subject.to_subject_key()?;
        if frames.is_empty() {
            return Err(StorageError::EmptyBatch.into());
        }
        if frames.len() > MAX_BATCH_TEMPLATES {
            return Err(StorageError::BatchTooLarge.into());
        }

        let mut templates = Vec::with_capacity(frames.len());
        let mut qualities = Vec::with_capacity(frames.len());
        for frame in frames {
            let extracted =
                evaluate_capture_and_extract(detector, quality_assessor, embedder, frame, gate)
                    .map_err(|r| RepositoryError::CaptureRejected(scrub_rejection(r)))?;
            let encoded = extracted
                .template
                .encode()
                .map_err(|e| RepositoryError::CoreError(scrub_error(&e)))?;
            let _decoded = Template::decode(&encoded)
                .map_err(|e| RepositoryError::CoreError(scrub_error(&e)))?;
            qualities.push(extracted.quality);
            templates.push(extracted.template);
        }

        let batch = TemplateBatch::new(templates)?;
        self.repository.create_exclusive(&key, batch)?;
        Ok(qualities)
    }

    /// Strict 1:1 offline verification of `subject` against its stored template.
    ///
    /// Uses the fixed `T10` context: `OfflineUnattested`, no PAD and no device risk. An absent
    /// identity or an unsupported record fails before any capture evaluation or comparison.
    ///
    /// # Errors
    ///
    /// [`RepositoryError::Storage`] (`NotFound`, `SubjectMismatch`, `CorruptRecord`,
    /// `ReadFailed`, ...), [`RepositoryError::UnsupportedTemplateCount`],
    /// [`RepositoryError::CaptureRejected`] or [`RepositoryError::CoreError`].
    #[allow(clippy::too_many_arguments)]
    pub fn verify_1to1<D, Q, E>(
        &self,
        subject: &OpaqueSubjectId,
        detector: &D,
        quality_assessor: &Q,
        embedder: &E,
        frame: &FrameRef<'_>,
        policy: &ThresholdPolicy,
        session_id: SessionId,
        evidence_policy: &EvidencePolicy,
    ) -> Result<VerificationReport, RepositoryError>
    where
        D: KeypointFaceDetector + ?Sized,
        Q: KeypointQualityAssessor + ?Sized,
        E: KeypointFaceEmbedder + ?Sized,
    {
        let t_total = Instant::now();
        let key = subject.to_subject_key()?;
        let set = read_checked(&self.repository, &key)?;
        let [enrolled] = set.templates() else {
            return Err(RepositoryError::UnsupportedTemplateCount { count: set.len() });
        };

        verify_against_enrolled(
            subject.clone(),
            || Ok(enrolled.clone()),
            &self.comparisons_executed,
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
            t_total,
        )
        .map_err(from_store_error)
    }

    /// Deletes every template of `subject`.
    ///
    /// This performs **no authorization**: the application must have authorized the actor, and
    /// must decide explicitly before enrolling the same identity again.
    ///
    /// # Errors
    ///
    /// [`RepositoryError::Storage`] (`NotFound`, `DeleteFailed`, `InvalidIdentity`).
    pub fn delete_subject(
        &self,
        subject: &OpaqueSubjectId,
    ) -> Result<DeletionReceipt, RepositoryError> {
        let key = subject.to_subject_key()?;
        Ok(self.repository.delete_all(&key)?)
    }
}
