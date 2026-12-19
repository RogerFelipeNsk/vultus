#![allow(missing_docs, clippy::unwrap_used)]

use vultus_core::assurance::AssuranceLevel;
use vultus_core::capture::CaptureIssue;
use vultus_core::error::ErrorCode;
use vultus_core::frame::{FrameRef, PixelFormat, Rotation};
use vultus_core::model::{
    FaceDetection, FaceEmbedder, InferenceError, ModelDescriptor, ModelId, ModelTask,
};
use vultus_core::policy::{
    ApprovalFloor, Decision, DecisionPolicy, InconclusiveAction, PolicyId, PolicyVerdict,
    RejectionReason, ThresholdPolicy, evaluate_policy,
};
use vultus_core::signals::{
    DeviceRiskAssessment, LivenessAssessment, LivenessMode, QualityAssessment, QualityGate, Score,
    SignalOrigin, Similarity, SimilaritySignal, VerificationSignals,
};
use vultus_core::template::{AcceptedCapture, TEMPLATE_FORMAT_VERSION_V1, Template, compare};
use vultus_core::verification::{EvidencePolicy, SessionId, VerificationOutcome};

struct StubEmbedder {
    descriptor: ModelDescriptor,
    embedding: Vec<f32>,
}

impl FaceEmbedder for StubEmbedder {
    fn descriptor(&self) -> &ModelDescriptor {
        &self.descriptor
    }

    fn embed(
        &self,
        _frame: &FrameRef<'_>,
        _face: Option<&FaceDetection>,
    ) -> Result<Vec<f32>, InferenceError> {
        Ok(self.embedding.clone())
    }
}

fn make_frame(width: u32, height: u32, fill: u8) -> (Vec<u8>, Rotation) {
    let len = usize::try_from(width).unwrap() * usize::try_from(height).unwrap() * 3;
    (vec![fill; len], Rotation::Deg0)
}

#[test]
#[allow(non_snake_case)]
fn REQ_POL_001_similarity_alone_cannot_approve_even_with_dishonest_policy() {
    struct AlwaysApprovePolicy {
        id: PolicyId,
        floor: ApprovalFloor,
    }
    impl DecisionPolicy for AlwaysApprovePolicy {
        fn policy_id(&self) -> &PolicyId {
            &self.id
        }

        fn approval_floor(&self) -> &ApprovalFloor {
            &self.floor
        }

        fn evaluate(&self, _signals: &VerificationSignals) -> PolicyVerdict {
            PolicyVerdict::Approve
        }
    }

    let rogue = AlwaysApprovePolicy {
        id: PolicyId::new("rogue-test", "1.0.0").unwrap(),
        floor: ApprovalFloor::new(
            QualityGate::new(Score::new(0.70).unwrap()),
            Similarity::new(0.60).unwrap(),
            Score::new(0.70).unwrap(),
        )
        .unwrap(),
    };
    let clean_quality =
        QualityAssessment::new(Score::new(0.95).unwrap(), vec![], SignalOrigin::Heuristic);
    let high_sim = SimilaritySignal::new(Similarity::new(0.999).unwrap(), SignalOrigin::Heuristic);
    let live_ok = LivenessAssessment::new(
        LivenessMode::Passive,
        Score::new(0.95).unwrap(),
        SignalOrigin::Heuristic,
    );

    // Missing liveness -> core invariant rejects with MissingRequiredSignal
    let missing_liveness =
        VerificationSignals::new(clean_quality.clone(), Some(high_sim.clone()), None, None);
    let dec_no_live = evaluate_policy(&rogue, &missing_liveness);
    assert_eq!(
        dec_no_live,
        Decision::Rejected(RejectionReason::MissingRequiredSignal)
    );

    // Missing similarity -> core invariant rejects with MissingRequiredSignal
    let missing_sim =
        VerificationSignals::new(clean_quality.clone(), None, Some(live_ok.clone()), None);
    let dec_no_sim = evaluate_policy(&rogue, &missing_sim);
    assert_eq!(
        dec_no_sim,
        Decision::Rejected(RejectionReason::MissingRequiredSignal)
    );

    // Signals present below the policy's declared ApprovalFloor -> rejected with specific reason
    let low_quality = VerificationSignals::new(
        QualityAssessment::new(Score::new(0.01).unwrap(), vec![], SignalOrigin::Heuristic),
        Some(high_sim.clone()),
        Some(live_ok.clone()),
        None,
    );
    assert_eq!(
        evaluate_policy(&rogue, &low_quality),
        Decision::Rejected(RejectionReason::QualityBelowThreshold)
    );

    let low_sim = VerificationSignals::new(
        clean_quality.clone(),
        Some(SimilaritySignal::new(
            Similarity::new(-1.0).unwrap(),
            SignalOrigin::Heuristic,
        )),
        Some(live_ok.clone()),
        None,
    );
    assert_eq!(
        evaluate_policy(&rogue, &low_sim),
        Decision::Rejected(RejectionReason::SimilarityBelowThreshold)
    );

    let low_live = VerificationSignals::new(
        clean_quality.clone(),
        Some(high_sim.clone()),
        Some(LivenessAssessment::new(
            LivenessMode::Passive,
            Score::new(0.0).unwrap(),
            SignalOrigin::Heuristic,
        )),
        None,
    );
    assert_eq!(
        evaluate_policy(&rogue, &low_live),
        Decision::Rejected(RejectionReason::LivenessBelowThreshold)
    );

    // Reference ThresholdPolicy also never approves by omission when liveness is absent
    let ref_policy = ThresholdPolicy::placeholder_defaults(PolicyId::new("ref", "0.1").unwrap());
    assert_eq!(
        evaluate_policy(&ref_policy, &missing_liveness).inconclusive_action(),
        Some(InconclusiveAction::RequireAdditionalStep)
    );

    // Quality + similarity + liveness meeting declared floors -> device risk optional per policy
    let without_risk = VerificationSignals::new(clean_quality, Some(high_sim), Some(live_ok), None);
    assert!(evaluate_policy(&rogue, &without_risk).is_approved());
}

#[test]
#[allow(non_snake_case)]
fn REQ_TPL_004_template_requires_model_and_rejects_mismatched_comparison() {
    let (buf, rot) = make_frame(4, 4, 0x11);
    let frame = FrameRef::from_contiguous(4, 4, PixelFormat::Rgb8, &buf, rot, 1_000).unwrap();
    let gate = QualityGate::new(Score::new(0.7).unwrap());
    let qa = QualityAssessment::new(Score::new(0.9).unwrap(), vec![], SignalOrigin::Heuristic);
    let capture = AcceptedCapture::try_new(qa, &frame, &gate).unwrap();

    let arcface_v1 = ModelId::new("arcface-mobile", "1.0.0").unwrap();
    let arcface_v2 = ModelId::new("arcface-mobile", "2.0.0").unwrap();
    let mobile_v1 = ModelId::new("mobilefacenet", "1.0.0").unwrap();

    let tpl_arc1 =
        Template::from_accepted_capture(&capture, arcface_v1.clone(), vec![1.0, 0.0]).unwrap();
    let tpl_arc2 = Template::from_accepted_capture(&capture, arcface_v2, vec![1.0, 0.0]).unwrap();
    let tpl_mob1 = Template::from_accepted_capture(&capture, mobile_v1, vec![1.0, 0.0]).unwrap();
    let tpl_arc1_dim3 =
        Template::from_accepted_capture(&capture, arcface_v1, vec![1.0, 0.0, 0.0]).unwrap();

    assert_eq!(
        compare(&tpl_arc1, &tpl_arc2).unwrap_err().code(),
        ErrorCode::ModelMismatch
    );
    assert_eq!(
        compare(&tpl_arc1, &tpl_mob1).unwrap_err().code(),
        ErrorCode::ModelMismatch
    );
    assert_eq!(
        compare(&tpl_arc1, &tpl_arc1_dim3).unwrap_err().code(),
        ErrorCode::DimensionMismatch
    );
}

#[test]
#[allow(non_snake_case)]
fn REQ_ENR_002_enrollment_requires_approved_quality_and_matching_frame() {
    let (buf1, rot1) = make_frame(4, 4, 0x22);
    let frame1 = FrameRef::from_contiguous(4, 4, PixelFormat::Rgb8, &buf1, rot1, 1_000).unwrap();
    let (buf2, rot2) = make_frame(4, 4, 0x33);
    let frame2 = FrameRef::from_contiguous(4, 4, PixelFormat::Rgb8, &buf2, rot2, 2_000).unwrap();

    let gate = QualityGate::new(Score::new(0.8).unwrap());

    let qa_issues = QualityAssessment::new(
        Score::new(0.95).unwrap(),
        vec![CaptureIssue::InsufficientLighting],
        SignalOrigin::Heuristic,
    );
    assert_eq!(
        AcceptedCapture::try_new(qa_issues, &frame1, &gate)
            .unwrap_err()
            .code(),
        ErrorCode::CaptureQualityFailed
    );

    let qa_low = QualityAssessment::new(Score::new(0.79).unwrap(), vec![], SignalOrigin::Heuristic);
    assert_eq!(
        AcceptedCapture::try_new(qa_low, &frame1, &gate)
            .unwrap_err()
            .code(),
        ErrorCode::CaptureQualityFailed
    );

    let qa_ok = QualityAssessment::new(Score::new(0.85).unwrap(), vec![], SignalOrigin::Heuristic);
    let capture = AcceptedCapture::try_new(qa_ok, &frame1, &gate).unwrap();

    let model = ModelId::new("stub-embedder", "1.0.0").unwrap();
    let embedder = StubEmbedder {
        descriptor: ModelDescriptor::new(model, ModelTask::FaceEmbedding, [0x11; 32], 112, 112)
            .unwrap(),
        embedding: vec![0.6, 0.8],
    };

    // Divergent frame must fail with FrameMismatch (C2)
    let err = Template::extract(&capture, &embedder, &frame2, None).unwrap_err();
    assert_eq!(err.code(), ErrorCode::FrameMismatch);

    // Exact approved frame succeeds
    let tpl = Template::extract(&capture, &embedder, &frame1, None).unwrap();
    assert_eq!(tpl.dimension(), 2);
}

#[test]
#[allow(non_snake_case)]
fn REQ_TPL_005_REQ_PRV_003_core_types_never_retain_selfie_bytes() {
    let sentinel = [0xDE, 0xAD, 0xBE, 0xEF, 0xCA, 0xFE, 0xBA, 0xBE];
    let mut frame_buf = Vec::new();
    for _ in 0..6 {
        frame_buf.extend_from_slice(&sentinel);
    }
    // 4x4 RGB8 = 48 bytes containing repeated sentinel pattern
    let frame =
        FrameRef::from_contiguous(4, 4, PixelFormat::Rgb8, &frame_buf, Rotation::Deg0, 42).unwrap();
    let gate = QualityGate::new(Score::new(0.5).unwrap());
    let qa = QualityAssessment::new(Score::new(0.9).unwrap(), vec![], SignalOrigin::Heuristic);
    let capture = AcceptedCapture::try_new(qa, &frame, &gate).unwrap();
    let model = ModelId::new("privacy-check", "1.0.0").unwrap();
    let tpl = Template::from_accepted_capture(&capture, model, vec![0.5, 0.5]).unwrap();
    let encoded = tpl.encode().unwrap();

    assert!(
        !encoded.windows(sentinel.len()).any(|w| w == sentinel),
        "encoded template must never contain frame/selfie bytes"
    );
    assert_eq!(
        encoded.len(),
        15 + "privacy-check".len() + "1.0.0".len() + 8
    );
    assert_eq!(capture.frame_dimensions(), (4, 4));
}

#[test]
#[allow(non_snake_case)]
fn REQ_POL_005_REQ_OFF_001_outcome_always_carries_policy_id_and_assurance() {
    let policy_id = PolicyId::new("audit-policy", "2026.12").unwrap();
    let policy = ThresholdPolicy::placeholder_defaults(policy_id.clone());
    let session = SessionId::new("session-001").unwrap();

    let signals = VerificationSignals::new(
        QualityAssessment::new(Score::new(0.9).unwrap(), vec![], SignalOrigin::Heuristic),
        Some(SimilaritySignal::new(
            Similarity::new(0.9).unwrap(),
            SignalOrigin::Heuristic,
        )),
        Some(LivenessAssessment::new(
            LivenessMode::Passive,
            Score::new(0.9).unwrap(),
            SignalOrigin::Heuristic,
        )),
        Some(DeviceRiskAssessment::new(
            Score::new(0.1).unwrap(),
            vec![],
            SignalOrigin::Platform,
        )),
    );

    for level in [
        AssuranceLevel::OfflineUnattested,
        AssuranceLevel::OfflineAttested,
        AssuranceLevel::Online,
    ] {
        let outcome = VerificationOutcome::evaluate(
            &policy,
            &signals,
            level,
            session.clone(),
            &EvidencePolicy::default(),
        );
        assert_eq!(outcome.policy_id(), &policy_id);
        assert_eq!(outcome.assurance(), level);
        assert!(outcome.decision().is_approved());
    }
    assert!(AssuranceLevel::OfflineUnattested.is_low_guarantee());
}

#[test]
#[allow(non_snake_case)]
fn REQ_VER_005_REQ_ENR_007_strictly_one_to_one_and_golden_template_v1() {
    let golden_bytes = include_bytes!("data/template_v1.bin");
    let decoded = Template::decode(golden_bytes).unwrap();

    assert_eq!(decoded.format_version(), TEMPLATE_FORMAT_VERSION_V1);
    assert_eq!(decoded.model().name(), "vultus-stub-embedder");
    assert_eq!(decoded.model().version(), "1.0.0");
    assert_eq!(decoded.embedding(), &[0.5_f32, -0.5_f32, 0.5_f32, 0.5_f32]);

    // Verify byte-for-byte layout against docs/specs/template-format.md
    assert_eq!(golden_bytes.len(), 56);
    assert_eq!(golden_bytes.get(0..4), Some(b"VLTT".as_slice()));
    assert_eq!(golden_bytes.get(4..6), Some(&1_u16.to_le_bytes()[..]));
    assert_eq!(golden_bytes.get(35), Some(&0x01_u8));
    assert_eq!(golden_bytes.get(36..40), Some(&4_u32.to_le_bytes()[..]));

    let reencoded = decoded.encode().unwrap();
    assert_eq!(reencoded.as_slice(), golden_bytes);

    // Strictly 1:1 self-comparison yields ~1.0 similarity
    let sim = compare(&decoded, &decoded).unwrap();
    assert!((sim.value() - 1.0).abs() < 1e-5);
}

#[test]
#[allow(non_snake_case)]
fn REQ_ENR_002_REQ_POL_001_quality_gate_boundary_and_missing_pad_risk_cannot_approve() {
    let gate = QualityGate::new(Score::new(0.70).unwrap());
    let at_floor =
        QualityAssessment::new(Score::new(0.70).unwrap(), vec![], SignalOrigin::Heuristic);
    let below_floor =
        QualityAssessment::new(Score::new(0.6999).unwrap(), vec![], SignalOrigin::Heuristic);
    assert!(gate.is_satisfied(&at_floor));
    assert!(!gate.is_satisfied(&below_floor));

    let pid = PolicyId::new("poc-missing-signals", "1.0.0").unwrap();
    let default_policy = ThresholdPolicy::placeholder_defaults(pid.clone());
    let mut strict_cfg = default_policy.config().clone();
    strict_cfg.policy_id = pid;
    strict_cfg.require_liveness = true;
    strict_cfg.require_device_risk = true;
    let strict_policy = ThresholdPolicy::new(strict_cfg).unwrap();

    let signals = VerificationSignals::new(
        at_floor,
        Some(SimilaritySignal::new(
            Similarity::new(1.0).unwrap(),
            SignalOrigin::Heuristic,
        )),
        None,
        None,
    );

    let outcome_default = VerificationOutcome::evaluate(
        &default_policy,
        &signals,
        AssuranceLevel::OfflineUnattested,
        SessionId::new("sess-default").unwrap(),
        &EvidencePolicy::default(),
    );
    assert!(!outcome_default.decision().is_approved());
    assert_eq!(
        outcome_default.decision().inconclusive_action(),
        Some(InconclusiveAction::RequireAdditionalStep)
    );
    assert_eq!(
        outcome_default.assurance(),
        AssuranceLevel::OfflineUnattested
    );

    let outcome_strict = VerificationOutcome::evaluate(
        &strict_policy,
        &signals,
        AssuranceLevel::OfflineUnattested,
        SessionId::new("sess-strict").unwrap(),
        &EvidencePolicy::default(),
    );
    assert_eq!(
        outcome_strict.decision().rejection_reason(),
        Some(RejectionReason::MissingRequiredSignal)
    );
}
