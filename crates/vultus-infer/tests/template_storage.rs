//! Offline 1:1 flow over a replaceable template repository, through the public API only
//! (`REQ-TPL-001`, `REQ-TPL-002`, `REQ-TPL-004`, `REQ-VER-002`, `REQ-VER-005`, `REQ-ENR-004`,
//! `REQ-ENR-005`, `REQ-ENR-006`, `REQ-LCY-001`, `REQ-LCY-002`, `ADR-0005`).
//!
//! Detector, quality and embedder are synthetic stand-ins: no weights, no images, no network.
//! The embedder derives a 2-D unit vector from the frame timestamp: `ts / 100` selects the
//! synthetic "person" (angle 1.2 rad apart) and `ts % 100` adds a small intra-person variation.
//! Timestamps `>= 9000` yield a below-gate quality score.
#![allow(missing_docs, clippy::expect_used, clippy::unwrap_used, clippy::panic)]
#![cfg(feature = "rt-tract")]

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Barrier, Mutex};
use std::thread;

use vultus_core::assurance::AssuranceLevel;
use vultus_core::error::ErrorCode;
use vultus_core::frame::{FrameRef, PixelFormat, Rotation};
use vultus_core::model::{
    BoundingBox, FaceDetection, InferenceError, InferenceErrorKind, ModelDescriptor, ModelId,
    ModelTask,
};
use vultus_core::policy::{DecisionPolicy, PolicyId, ThresholdPolicy};
use vultus_core::signals::{QualityAssessment, QualityGate, Score, SignalOrigin};
use vultus_core::storage::{
    DeletionReceipt, InMemoryTemplateRepository, MAX_BATCH_TEMPLATES, StorageError, SubjectKey,
    TemplateBatch, TemplateRepository, TemplateSet,
};
use vultus_core::verification::{EvidencePolicy, SessionId};
use vultus_infer::blazeface::{BlazeFaceScratch, DetectedFace};
use vultus_infer::pipeline::{
    ComparisonMatchResult, KeypointFaceDetector, KeypointFaceEmbedder, KeypointQualityAssessor,
    OpaqueSubjectId, VerificationReport,
};
use vultus_infer::preprocess::Point2f;
use vultus_infer::storage::{RepositoryEnrollmentService, RepositoryError};
use vultus_infer::yuv::FrameScratch;

const SENTINEL_SUBJECT: &str = "sentinel-subj-w4z8";
const SENTINEL_SESSION: &str = "sentinel-sess-s9k2";
const SENSITIVE: &str = "SENSITIVE_TEST_789";
/// Frame timestamps that make the corresponding synthetic stage fail with a sensitive message.
const TS_DETECTOR_FAILS: u64 = 787;
const TS_EMBEDDER_FAILS: u64 = 788;
const TS_QUALITY_FAILS: u64 = 789;

// --- synthetic models ----------------------------------------------------------------------

struct Det;
impl KeypointFaceDetector for Det {
    fn detect_faces_with_keypoints(
        &self,
        f: &FrameRef<'_>,
        _: &mut FrameScratch,
        _: &mut BlazeFaceScratch,
    ) -> Result<Vec<DetectedFace>, InferenceError> {
        if f.timestamp_ns() == TS_DETECTOR_FAILS {
            return Err(InferenceError::new(
                InferenceErrorKind::RuntimeFailure,
                ModelId::new("synthetic-detector", "1.0.0").expect("id"),
                SENSITIVE,
            ));
        }
        let bbox = BoundingBox::new(1.0, 1.0, 8.0, 8.0).expect("bbox");
        let p = |x, y| Point2f { x, y };
        Ok(vec![DetectedFace {
            detection: FaceDetection::new(
                bbox,
                Score::new(0.99).expect("score"),
                SignalOrigin::Heuristic,
            ),
            keypoints: [
                p(3., 3.),
                p(6., 3.),
                p(4., 5.),
                p(4., 7.),
                p(2., 4.),
                p(7., 4.),
            ],
        }])
    }
}

struct Qual(ModelDescriptor);
impl KeypointQualityAssessor for Qual {
    fn descriptor(&self) -> &ModelDescriptor {
        &self.0
    }
    fn assess_face_quality(
        &self,
        f: &FrameRef<'_>,
        _: &[Point2f; 6],
        _: &mut FrameScratch,
    ) -> Result<QualityAssessment, InferenceError> {
        if f.timestamp_ns() == TS_QUALITY_FAILS {
            return Err(InferenceError::new(
                InferenceErrorKind::RuntimeFailure,
                self.0.id().clone(),
                SENSITIVE,
            ));
        }
        let score = if f.timestamp_ns() >= 9000 { 0.1 } else { 0.95 };
        Ok(QualityAssessment::new(
            Score::new(score).expect("score"),
            vec![],
            SignalOrigin::Heuristic,
        ))
    }
}

struct Emb {
    desc: ModelDescriptor,
    dim: usize,
    calls: AtomicUsize,
}
impl Emb {
    fn new(name: &str, version: &str, dim: usize) -> Self {
        Self {
            desc: descriptor(name, version, ModelTask::FaceEmbedding),
            dim,
            calls: AtomicUsize::new(0),
        }
    }
    fn calls(&self) -> usize {
        self.calls.load(Ordering::SeqCst)
    }
}
impl KeypointFaceEmbedder for Emb {
    fn descriptor(&self) -> &ModelDescriptor {
        &self.desc
    }
    fn embed_face_with_keypoints(
        &self,
        f: &FrameRef<'_>,
        _: &[Point2f; 6],
        _: &mut FrameScratch,
    ) -> Result<Vec<f32>, InferenceError> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        let ts = f.timestamp_ns();
        if ts == TS_EMBEDDER_FAILS {
            return Err(InferenceError::new(
                InferenceErrorKind::RuntimeFailure,
                self.desc.id().clone(),
                SENSITIVE,
            ));
        }
        let person = f32::from(u16::try_from(ts / 100).expect("small"));
        let variation = f32::from(u16::try_from(ts % 100).expect("small"));
        let angle = person * 1.2 + variation * 0.01;
        let mut v = vec![angle.cos(), angle.sin()];
        v.resize(self.dim, 0.5);
        Ok(v)
    }
}

fn descriptor(name: &str, version: &str, task: ModelTask) -> ModelDescriptor {
    ModelDescriptor::new(
        ModelId::new(name, version).expect("id"),
        task,
        [0; 32],
        112,
        112,
    )
    .expect("descriptor")
}

// --- fault / corruption adapter (test-private) ------------------------------------------------

#[derive(Default)]
enum ReadMode {
    #[default]
    Normal,
    RelabelTo(SubjectKey),
    Empty,
    Duplicate,
}

#[derive(Default)]
struct Shim {
    inner: InMemoryTemplateRepository,
    fail_read: AtomicBool,
    fail_write: AtomicBool,
    fail_delete: AtomicBool,
    mode: Mutex<ReadMode>,
}

impl TemplateRepository for Shim {
    fn create_exclusive(&self, s: &SubjectKey, b: TemplateBatch) -> Result<(), StorageError> {
        if self.fail_write.load(Ordering::SeqCst) {
            return Err(StorageError::WriteFailed);
        }
        self.inner.create_exclusive(s, b)
    }
    fn read(&self, s: &SubjectKey) -> Result<TemplateSet, StorageError> {
        if self.fail_read.load(Ordering::SeqCst) {
            return Err(StorageError::ReadFailed);
        }
        let set = self.inner.read(s)?;
        let mode = self.mode.lock().map_err(|_| StorageError::ReadFailed)?;
        match &*mode {
            ReadMode::Normal => Ok(set),
            ReadMode::RelabelTo(k) => TemplateSet::new(k.clone(), set.templates().to_vec()),
            ReadMode::Empty => TemplateSet::new(s.clone(), vec![]),
            ReadMode::Duplicate => {
                let mut v = set.templates().to_vec();
                v.extend_from_slice(set.templates());
                TemplateSet::new(s.clone(), v)
            }
        }
    }
    fn delete_all(&self, s: &SubjectKey) -> Result<DeletionReceipt, StorageError> {
        if self.fail_delete.load(Ordering::SeqCst) {
            return Err(StorageError::DeleteFailed);
        }
        self.inner.delete_all(s)
    }
}

// --- helpers -------------------------------------------------------------------------------

struct Rig {
    qual: Qual,
    emb: Emb,
    policy: ThresholdPolicy,
    gate: QualityGate,
}

impl Rig {
    fn new() -> Self {
        let policy =
            ThresholdPolicy::placeholder_defaults(PolicyId::new("t17", "0.1.0").expect("id"));
        let gate = policy.approval_floor().quality();
        Self {
            qual: Qual(descriptor(
                "synthetic-quality",
                "1.0.0",
                ModelTask::QualityAssessment,
            )),
            emb: Emb::new("synthetic-embedder", "1.0.0", 2),
            policy,
            gate,
        }
    }
}

const PIXELS: [u8; 4 * 4 * 3] = [0; 4 * 4 * 3];

fn frame(ts: u64) -> FrameRef<'static> {
    FrameRef::from_contiguous(4, 4, PixelFormat::Rgb8, &PIXELS, Rotation::Deg0, ts).expect("frame")
}

fn id(s: &str) -> OpaqueSubjectId {
    OpaqueSubjectId::new(s).expect("id")
}

fn enroll<R: TemplateRepository>(
    svc: &RepositoryEnrollmentService<R>,
    rig: &Rig,
    s: &str,
    ts: u64,
) -> Result<QualityAssessment, RepositoryError> {
    svc.enroll(&id(s), &Det, &rig.qual, &rig.emb, &frame(ts), &rig.gate)
}

fn verify<R: TemplateRepository>(
    svc: &RepositoryEnrollmentService<R>,
    rig: &Rig,
    s: &str,
    ts: u64,
) -> Result<VerificationReport, RepositoryError> {
    verify_with(svc, rig, &rig.emb, s, ts)
}

fn verify_with<R: TemplateRepository>(
    svc: &RepositoryEnrollmentService<R>,
    rig: &Rig,
    emb: &Emb,
    s: &str,
    ts: u64,
) -> Result<VerificationReport, RepositoryError> {
    svc.verify_1to1(
        &id(s),
        &Det,
        &rig.qual,
        emb,
        &frame(ts),
        &rig.policy,
        SessionId::new(SENTINEL_SESSION).expect("session"),
        &EvidencePolicy::default(),
    )
}

fn assert_never_approved(r: &VerificationReport) {
    assert_eq!(r.outcome.assurance(), AssuranceLevel::OfflineUnattested);
    assert!(!r.outcome.decision().is_approved());
    assert!(!r.liveness_present && !r.device_risk_present);
}

fn shared() -> (Arc<Shim>, RepositoryEnrollmentService<Arc<Shim>>) {
    let shim = Arc::new(Shim::default());
    (Arc::clone(&shim), RepositoryEnrollmentService::new(shim))
}

// --- tests ---------------------------------------------------------------------------------

#[test]
fn a_and_b_are_isolated_and_cross_claims_never_match() {
    let rig = Rig::new();
    let svc = RepositoryEnrollmentService::new(InMemoryTemplateRepository::new());
    enroll(&svc, &rig, "subject-a", 100).expect("a");
    enroll(&svc, &rig, "subject-b", 200).expect("b");

    let a = verify(&svc, &rig, "subject-a", 105).expect("a");
    assert_eq!(a.comparison, ComparisonMatchResult::Match);
    assert_eq!(a.subject_id.as_str(), "subject-a");
    assert_never_approved(&a);
    let b = verify(&svc, &rig, "subject-b", 207).expect("b");
    assert_eq!(b.comparison, ComparisonMatchResult::Match);

    // Probe of B claiming A, and probe of A claiming B.
    let b_as_a = verify(&svc, &rig, "subject-a", 207).expect("report");
    assert_eq!(b_as_a.comparison, ComparisonMatchResult::NonMatch);
    assert!(b_as_a.similarity.similarity().value() < 0.45);
    assert_never_approved(&b_as_a);
    let a_as_b = verify(&svc, &rig, "subject-b", 105).expect("report");
    assert_eq!(a_as_b.comparison, ComparisonMatchResult::NonMatch);
    assert_never_approved(&a_as_b);
}

#[test]
fn duplicate_enrollment_is_refused_and_keeps_original() {
    let rig = Rig::new();
    let svc = RepositoryEnrollmentService::new(InMemoryTemplateRepository::new());
    enroll(&svc, &rig, "subject-a", 100).expect("a");
    assert_eq!(
        enroll(&svc, &rig, "subject-a", 200).err(),
        Some(RepositoryError::Storage(StorageError::AlreadyExists))
    );
    // If B's capture had overwritten A, a probe of person A would now be a NonMatch.
    let r = verify(&svc, &rig, "subject-a", 103).expect("report");
    assert_eq!(r.comparison, ComparisonMatchResult::Match);
}

#[test]
fn invalid_ids_fail_before_any_inference() {
    let rig = Rig::new();
    let svc = RepositoryEnrollmentService::new(InMemoryTemplateRepository::new());
    for bad in ["has space", "slash/id", "ação", &"x".repeat(129)] {
        let s = OpaqueSubjectId::new(bad).expect("legacy id accepts it");
        let inv = Some(RepositoryError::Storage(StorageError::InvalidIdentity));
        assert_eq!(
            svc.enroll(&s, &Det, &rig.qual, &rig.emb, &frame(100), &rig.gate)
                .err(),
            inv
        );
        assert_eq!(verify_for(&svc, &rig, &s).err(), inv);
        assert_eq!(svc.delete_subject(&s).err(), inv);
    }
    assert_eq!(rig.emb.calls(), 0);
    assert_eq!(svc.comparisons_executed(), 0);
}

fn verify_for<R: TemplateRepository>(
    svc: &RepositoryEnrollmentService<R>,
    rig: &Rig,
    s: &OpaqueSubjectId,
) -> Result<VerificationReport, RepositoryError> {
    svc.verify_1to1(
        s,
        &Det,
        &rig.qual,
        &rig.emb,
        &frame(100),
        &rig.policy,
        SessionId::new("sess").expect("session"),
        &EvidencePolicy::default(),
    )
}

#[test]
fn batch_limits_multiple_templates_and_unsupported_verification() {
    let rig = Rig::new();
    let svc = RepositoryEnrollmentService::new(InMemoryTemplateRepository::new());
    let a = id("subject-a");

    let none: [FrameRef<'_>; 0] = [];
    assert_eq!(
        svc.enroll_batch(&a, &Det, &rig.qual, &rig.emb, &none, &rig.gate)
            .err(),
        Some(RepositoryError::Storage(StorageError::EmptyBatch))
    );
    let too_many: Vec<_> = (0..=MAX_BATCH_TEMPLATES as u64)
        .map(|i| frame(100 + i))
        .collect();
    assert_eq!(
        svc.enroll_batch(&a, &Det, &rig.qual, &rig.emb, &too_many, &rig.gate)
            .err(),
        Some(RepositoryError::Storage(StorageError::BatchTooLarge))
    );
    assert_eq!(rig.emb.calls(), 0, "limits are checked before inference");

    let ok: Vec<_> = (0..MAX_BATCH_TEMPLATES as u64)
        .map(|i| frame(100 + i))
        .collect();
    let q = svc
        .enroll_batch(&a, &Det, &rig.qual, &rig.emb, &ok, &rig.gate)
        .expect("batch of 8");
    assert_eq!(q.len(), MAX_BATCH_TEMPLATES);

    // A multi-template record cannot be verified in this version: no aggregation, no comparison.
    let calls = rig.emb.calls();
    assert_eq!(
        verify(&svc, &rig, "subject-a", 101).err(),
        Some(RepositoryError::UnsupportedTemplateCount {
            count: MAX_BATCH_TEMPLATES
        })
    );
    assert_eq!(svc.comparisons_executed(), 0);
    assert_eq!(rig.emb.calls(), calls, "probe not even captured");

    // The batch can still be deleted as a whole.
    assert_eq!(
        svc.delete_subject(&a).expect("delete").removed(),
        MAX_BATCH_TEMPLATES
    );
}

#[test]
fn failure_in_the_middle_of_a_batch_has_no_partial_effect() {
    let rig = Rig::new();
    let (shim, svc) = shared();
    let a = id("subject-a");

    let frames = [frame(100), frame(101), frame(9000), frame(102)];
    let err = svc
        .enroll_batch(&a, &Det, &rig.qual, &rig.emb, &frames, &rig.gate)
        .err();
    assert!(
        matches!(err, Some(RepositoryError::CaptureRejected(_))),
        "{err:?}"
    );
    assert_eq!(
        verify(&svc, &rig, "subject-a", 100).err(),
        Some(RepositoryError::Storage(StorageError::NotFound))
    );

    // Repository write failure after all frames were accepted: still nothing stored.
    shim.fail_write.store(true, Ordering::SeqCst);
    assert_eq!(
        svc.enroll_batch(&a, &Det, &rig.qual, &rig.emb, &frames[..2], &rig.gate)
            .err(),
        Some(RepositoryError::Storage(StorageError::WriteFailed))
    );
    shim.fail_write.store(false, Ordering::SeqCst);
    assert_eq!(
        svc.delete_subject(&a).err(),
        Some(RepositoryError::Storage(StorageError::NotFound))
    );
    svc.enroll_batch(&a, &Det, &rig.qual, &rig.emb, &frames[..2], &rig.gate)
        .expect("retry");
}

#[test]
fn adapter_read_and_delete_errors_are_typed_and_do_not_lose_data() {
    let rig = Rig::new();
    let (shim, svc) = shared();
    enroll(&svc, &rig, "subject-a", 100).expect("a");

    shim.fail_read.store(true, Ordering::SeqCst);
    assert_eq!(
        verify(&svc, &rig, "subject-a", 100).err(),
        Some(RepositoryError::Storage(StorageError::ReadFailed))
    );
    shim.fail_read.store(false, Ordering::SeqCst);

    shim.fail_delete.store(true, Ordering::SeqCst);
    assert_eq!(
        svc.delete_subject(&id("subject-a")).err(),
        Some(RepositoryError::Storage(StorageError::DeleteFailed))
    );
    shim.fail_delete.store(false, Ordering::SeqCst);
    assert_eq!(
        verify(&svc, &rig, "subject-a", 100)
            .expect("still enrolled")
            .comparison,
        ComparisonMatchResult::Match
    );
}

#[test]
fn model_version_and_dimension_mismatches_never_approve() {
    let rig = Rig::new();
    let svc = RepositoryEnrollmentService::new(InMemoryTemplateRepository::new());
    enroll(&svc, &rig, "subject-a", 100).expect("a");

    let other_version = Emb::new("synthetic-embedder", "2.0.0", 2);
    let other_name = Emb::new("another-embedder", "1.0.0", 2);
    for emb in [&other_version, &other_name] {
        match verify_with(&svc, &rig, emb, "subject-a", 100) {
            Err(RepositoryError::CoreError(e)) => assert_eq!(e.code(), ErrorCode::ModelMismatch),
            other => panic!("expected ModelMismatch, got {other:?}"),
        }
    }
    let other_dim = Emb::new("synthetic-embedder", "1.0.0", 3);
    match verify_with(&svc, &rig, &other_dim, "subject-a", 100) {
        Err(RepositoryError::CoreError(e)) => assert_eq!(e.code(), ErrorCode::DimensionMismatch),
        other => panic!("expected DimensionMismatch, got {other:?}"),
    }
}

#[test]
fn absent_identity_has_no_fallback_and_runs_no_comparison() {
    let rig = Rig::new();
    let svc = RepositoryEnrollmentService::new(InMemoryTemplateRepository::new());
    enroll(&svc, &rig, "subject-a", 100).expect("a");
    let calls = rig.emb.calls();
    // The probe is person A's face, but the claimed identity is unknown: no search among others.
    assert_eq!(
        verify(&svc, &rig, "subject-z", 100).err(),
        Some(RepositoryError::Storage(StorageError::NotFound))
    );
    assert_eq!(svc.comparisons_executed(), 0);
    assert_eq!(rig.emb.calls(), calls);
}

#[test]
fn deleting_a_preserves_b_and_reenrollment_is_an_explicit_new_operation() {
    let rig = Rig::new();
    let svc = RepositoryEnrollmentService::new(InMemoryTemplateRepository::new());
    enroll(&svc, &rig, "subject-a", 100).expect("a");
    enroll(&svc, &rig, "subject-b", 200).expect("b");

    assert_eq!(
        svc.delete_subject(&id("subject-a"))
            .expect("delete")
            .removed(),
        1
    );
    assert_eq!(
        verify(&svc, &rig, "subject-a", 100).err(),
        Some(RepositoryError::Storage(StorageError::NotFound))
    );
    assert_eq!(
        svc.delete_subject(&id("subject-a")).err(),
        Some(RepositoryError::Storage(StorageError::NotFound))
    );
    assert_eq!(
        verify(&svc, &rig, "subject-b", 201).expect("b").comparison,
        ComparisonMatchResult::Match
    );
    // Same identity, different person: allowed only because the application deleted first.
    enroll(&svc, &rig, "subject-a", 300).expect("re-enroll");
    assert_eq!(
        verify(&svc, &rig, "subject-a", 100)
            .expect("report")
            .comparison,
        ComparisonMatchResult::NonMatch
    );
}

#[test]
fn repeated_verification_is_stable_and_new_instances_start_empty() {
    let rig = Rig::new();
    let svc = RepositoryEnrollmentService::new(InMemoryTemplateRepository::new());
    enroll(&svc, &rig, "subject-a", 100).expect("a");
    let first = verify(&svc, &rig, "subject-a", 104).expect("1");
    let second = verify(&svc, &rig, "subject-a", 104).expect("2");
    assert_eq!(first.similarity, second.similarity);
    assert_eq!(first.comparison, second.comparison);
    assert_eq!(svc.comparisons_executed(), 2);

    let fresh = RepositoryEnrollmentService::new(InMemoryTemplateRepository::new());
    assert_eq!(
        verify(&fresh, &rig, "subject-a", 104).err(),
        Some(RepositoryError::Storage(StorageError::NotFound))
    );
}

#[test]
fn corrupt_adapter_responses_are_rejected_before_comparison() {
    let rig = Rig::new();
    let (shim, svc) = shared();
    enroll(&svc, &rig, "subject-a", 100).expect("a");
    enroll(&svc, &rig, "subject-b", 200).expect("b");

    // Valid record of B returned for A: accidental swap detected by the label check.
    *shim.mode.lock().expect("lock") =
        ReadMode::RelabelTo(SubjectKey::new("subject-b").expect("k"));
    assert_eq!(
        verify(&svc, &rig, "subject-a", 200).err(),
        Some(RepositoryError::Storage(StorageError::SubjectMismatch))
    );
    *shim.mode.lock().expect("lock") = ReadMode::Empty;
    assert_eq!(
        verify(&svc, &rig, "subject-a", 100).err(),
        Some(RepositoryError::Storage(StorageError::CorruptRecord))
    );
    // A record that silently grew is not verified either (no aggregation).
    *shim.mode.lock().expect("lock") = ReadMode::Duplicate;
    assert_eq!(
        verify(&svc, &rig, "subject-a", 100).err(),
        Some(RepositoryError::UnsupportedTemplateCount { count: 2 })
    );
    assert_eq!(svc.comparisons_executed(), 0);

    // Documented limit: a trusted adapter that relabels consistently is not detectable here.
    // (Not asserted as a guarantee; see docs/specs/template-storage.md.)
    *shim.mode.lock().expect("lock") = ReadMode::Normal;
    assert_eq!(
        verify(&svc, &rig, "subject-a", 100)
            .expect("healthy again")
            .comparison,
        ComparisonMatchResult::Match
    );
}

#[test]
fn concurrent_enrollment_of_one_identity_has_exactly_one_winner() {
    const THREADS: usize = 16;
    let repo = Arc::new(InMemoryTemplateRepository::new());
    let barrier = Arc::new(Barrier::new(THREADS));
    let handles: Vec<_> = (0..THREADS)
        .map(|i| {
            let repo = Arc::clone(&repo);
            let barrier = Arc::clone(&barrier);
            thread::spawn(move || {
                let rig = Rig::new();
                let svc = RepositoryEnrollmentService::new(repo);
                barrier.wait();
                enroll(
                    &svc,
                    &rig,
                    "subject-a",
                    100 + u64::try_from(i).expect("small") * 100,
                )
            })
        })
        .collect();
    let results: Vec<_> = handles
        .into_iter()
        .map(|h| h.join().expect("join"))
        .collect();
    assert_eq!(results.iter().filter(|r| r.is_ok()).count(), 1);
    assert!(
        results
            .iter()
            .filter_map(|r| r.as_ref().err())
            .all(|e| *e == RepositoryError::Storage(StorageError::AlreadyExists))
    );
}

#[test]
fn debug_display_and_error_chains_never_leak_identity_or_vectors() {
    let rig = Rig::new();
    let (shim, svc) = shared();
    enroll(&svc, &rig, SENTINEL_SUBJECT, 123).expect("enroll");

    let mut rendered = vec![format!("{svc:?}"), format!("{shim:?}", shim = shim.inner)];
    let mut errors: Vec<RepositoryError> = Vec::new();
    errors.extend(enroll(&svc, &rig, SENTINEL_SUBJECT, 123).err()); // AlreadyExists
    errors.extend(verify(&svc, &rig, "subject-absent", 123).err()); // NotFound
    errors.extend(svc.delete_subject(&id("subject-absent")).err());
    shim.fail_read.store(true, Ordering::SeqCst);
    errors.extend(verify(&svc, &rig, SENTINEL_SUBJECT, 123).err());
    shim.fail_read.store(false, Ordering::SeqCst);
    *shim.mode.lock().expect("lock") =
        ReadMode::RelabelTo(SubjectKey::new("subject-b").expect("k"));
    errors.extend(verify(&svc, &rig, SENTINEL_SUBJECT, 123).err());
    *shim.mode.lock().expect("lock") = ReadMode::Duplicate;
    errors.extend(verify(&svc, &rig, SENTINEL_SUBJECT, 123).err());
    *shim.mode.lock().expect("lock") = ReadMode::Normal;
    errors.extend(enroll(&svc, &rig, SENTINEL_SUBJECT, 9000).err()); // quality rejection
    let other = Emb::new("synthetic-embedder", "2.0.0", 2);
    errors.extend(verify_with(&svc, &rig, &other, SENTINEL_SUBJECT, 123).err()); // core error
    assert!(
        errors.len() >= 8,
        "every scenario must produce an error: {}",
        errors.len()
    );

    for e in &errors {
        rendered.push(format!("{e}"));
        rendered.push(format!("{e:?}"));
        let mut cur: Option<&dyn std::error::Error> = std::error::Error::source(e);
        while let Some(inner) = cur {
            rendered.push(inner.to_string());
            rendered.push(format!("{inner:?}"));
            cur = inner.source();
        }
    }
    let ok = verify(&svc, &rig, SENTINEL_SUBJECT, 123).expect("report");
    // Legitimate access to the fields is preserved...
    assert_eq!(ok.subject_id.as_str(), SENTINEL_SUBJECT);
    // ...but the full report, every nested type and the stored templates are redacted in Debug.
    rendered.push(format!("{ok:?}"));
    rendered.push(format!("{ok:#?}"));
    rendered.push(format!("{:?}", ok.subject_id));
    rendered.push(format!("{:?}", ok.outcome));
    let set = shim
        .read(&SubjectKey::new(SENTINEL_SUBJECT).expect("key"))
        .expect("set");
    rendered.push(format!("{:?}", set.templates()));
    rendered.push(format!("{set:?}"));

    // Intra-person sentinel vector components for ts=123: cos/sin(1.2 + 0.23).
    let angle = 1.2_f32 + 0.23;
    let digits = [format!("{:.4}", angle.cos()), format!("{:.4}", angle.sin())];
    for text in &rendered {
        assert!(!text.contains(SENTINEL_SUBJECT), "{text}");
        assert!(!text.contains(SENTINEL_SESSION), "{text}");
        assert!(!text.contains(SENSITIVE), "{text}");
        assert!(!text.contains("VLTT"), "{text}");
        for d in &digits {
            assert!(!text.contains(d.as_str()), "{text}");
        }
    }
}

fn assert_scrubbed(e: &RepositoryError) {
    let mut texts = vec![format!("{e}"), format!("{e:?}"), format!("{e:#?}")];
    let mut cur: Option<&dyn std::error::Error> = std::error::Error::source(e);
    while let Some(inner) = cur {
        texts.push(inner.to_string());
        texts.push(format!("{inner:?}"));
        cur = inner.source();
    }
    for t in &texts {
        assert!(!t.contains(SENSITIVE), "{t}");
    }
}

#[test]
fn free_text_of_inference_failures_is_scrubbed_on_enroll_and_verify_keeping_the_code() {
    let rig = Rig::new();
    for ts in [TS_DETECTOR_FAILS, TS_EMBEDDER_FAILS, TS_QUALITY_FAILS] {
        let (shim, svc) = shared();

        // Enrollment: typed code is preserved, text is not, and nothing is written.
        let err = enroll(&svc, &rig, "subject-a", ts).expect_err("must fail");
        match &err {
            RepositoryError::CaptureRejected(rej) => {
                assert_eq!(rej.error_code(), ErrorCode::InferenceFailed, "ts={ts}");
            }
            other => panic!("unexpected {other:?}"),
        }
        assert_scrubbed(&err);
        assert_eq!(
            shim.read(&SubjectKey::new("subject-a").expect("key")).err(),
            Some(StorageError::NotFound),
            "failed enrollment must not write"
        );
        // Mid-batch failure: no write either.
        let frames = [frame(100), frame(ts), frame(101)];
        let err = svc
            .enroll_batch(
                &id("subject-a"),
                &Det,
                &rig.qual,
                &rig.emb,
                &frames,
                &rig.gate,
            )
            .expect_err("must fail");
        assert_scrubbed(&err);
        assert_eq!(
            shim.read(&SubjectKey::new("subject-a").expect("key")).err(),
            Some(StorageError::NotFound)
        );

        // Verification: same failure on the probe, enrollment intact, no comparison.
        enroll(&svc, &rig, "subject-a", 100).expect("a");
        let err = verify(&svc, &rig, "subject-a", ts).expect_err("must fail");
        match &err {
            RepositoryError::CaptureRejected(rej) => {
                assert_eq!(rej.error_code(), ErrorCode::InferenceFailed, "ts={ts}");
            }
            other => panic!("unexpected {other:?}"),
        }
        assert_scrubbed(&err);
        assert_eq!(svc.comparisons_executed(), 0);
        assert_eq!(
            verify(&svc, &rig, "subject-a", 101)
                .expect("still enrolled")
                .comparison,
            ComparisonMatchResult::Match
        );
    }
}
