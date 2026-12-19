//! Typed verification outcomes binding decision, assurance, policy version, and filtered
//! technical evidence (`REQ-VER-004`, `REQ-POL-005`, `REQ-OFF-001`, `REQ-PRV-003`).

use core::fmt;

use crate::assurance::AssuranceLevel;
use crate::error::{Error, ErrorCode};
use crate::policy::{Decision, DecisionPolicy, PolicyId, evaluate_policy};
use crate::signals::{
    DeviceRiskAssessment, LivenessAssessment, QualityAssessment, SimilaritySignal,
    VerificationSignals,
};

/// Unique session identifier bound to a verification outcome (`REQ-VER-004`).
#[derive(Clone, PartialEq, Eq, Hash)]
pub struct SessionId(String);

/// Redacted `Debug`: the session identifier is only reachable through [`SessionId::as_str`].
impl fmt::Debug for SessionId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("SessionId(<redacted>)")
    }
}

impl SessionId {
    /// Creates a validated non-empty [`SessionId`].
    ///
    /// # Errors
    ///
    /// Returns [`ErrorCode::InvalidCaptureState`] if `id` is empty or whitespace-only.
    pub fn new(id: impl Into<String>) -> Result<Self, Error> {
        let id = id.into();
        if id.trim().is_empty() {
            return Err(Error::new(
                ErrorCode::InvalidCaptureState,
                "identificador de sessão não pode ser vazio",
            ));
        }
        Ok(Self(id))
    }

    /// Returns the session identifier string.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// Privacy minimization filter controlling which technical evidences are exposed on
/// [`VerificationOutcome`] (`REQ-VER-004`, `REQ-PRV-003`).
///
/// Defaults to omitting all technical signals (`Default::default()`).
#[allow(clippy::struct_excessive_bools)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct EvidencePolicy {
    /// Include quality assessment in outcome evidence.
    pub include_quality: bool,
    /// Include similarity signal in outcome evidence.
    pub include_similarity: bool,
    /// Include liveness assessment in outcome evidence.
    pub include_liveness: bool,
    /// Include device risk assessment in outcome evidence.
    pub include_device_risk: bool,
}

impl EvidencePolicy {
    /// Returns `true` if all evidence categories are suppressed.
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        !self.include_quality
            && !self.include_similarity
            && !self.include_liveness
            && !self.include_device_risk
    }
}

/// Technical evidence filtered according to [`EvidencePolicy`] (`REQ-VER-004`).
#[derive(Debug, Clone, PartialEq)]
pub struct VerificationEvidence {
    /// Facial quality assessment if permitted by policy.
    pub quality: Option<QualityAssessment>,
    /// Similarity signal if permitted by policy and evaluated.
    pub similarity: Option<SimilaritySignal>,
    /// Liveness assessment if permitted by policy and evaluated.
    pub liveness: Option<LivenessAssessment>,
    /// Device risk assessment if permitted by policy and evaluated.
    pub device_risk: Option<DeviceRiskAssessment>,
}

/// Typed 1:1 verification outcome carrying decision, assurance level, policy id+version, session
/// identifier, and optional policy-filtered evidences (`REQ-VER-004`, `REQ-POL-005`, `REQ-OFF-001`).
///
/// # Type safety (`REQ-POL-001`)
///
/// `VerificationOutcome` cannot be forged directly or created solely from a similarity score:
///
/// ```compile_fail
/// use vultus_core::assurance::AssuranceLevel;
/// use vultus_core::policy::{ApprovalProof, Decision, PolicyId};
/// use vultus_core::verification::{SessionId, VerificationOutcome};
///
/// let _forged = VerificationOutcome {
///     decision: Decision::Approved(ApprovalProof { _private: () }),
///     assurance: AssuranceLevel::Online,
///     policy_id: PolicyId::new("p", "1").unwrap(),
///     session_id: SessionId::new("s").unwrap(),
///     evidence: None,
/// };
/// ```
#[derive(Debug, PartialEq)]
pub struct VerificationOutcome {
    decision: Decision,
    assurance: AssuranceLevel,
    policy_id: PolicyId,
    session_id: SessionId,
    evidence: Option<VerificationEvidence>,
}

impl VerificationOutcome {
    /// Evaluates `signals` under `policy` and constructs a [`VerificationOutcome`] (`REQ-VER-004`,
    /// `REQ-POL-001`, `REQ-POL-005`, `REQ-OFF-001`).
    #[must_use]
    pub fn evaluate<P: DecisionPolicy + ?Sized>(
        policy: &P,
        signals: &VerificationSignals,
        assurance: AssuranceLevel,
        session_id: SessionId,
        evidence_policy: &EvidencePolicy,
    ) -> Self {
        let decision = evaluate_policy(policy, signals);
        let evidence = if evidence_policy.is_empty() {
            None
        } else {
            Some(VerificationEvidence {
                quality: evidence_policy
                    .include_quality
                    .then(|| signals.quality().clone()),
                similarity: if evidence_policy.include_similarity {
                    signals.similarity().cloned()
                } else {
                    None
                },
                liveness: if evidence_policy.include_liveness {
                    signals.liveness().cloned()
                } else {
                    None
                },
                device_risk: if evidence_policy.include_device_risk {
                    signals.device_risk().cloned()
                } else {
                    None
                },
            })
        };

        Self {
            decision,
            assurance,
            policy_id: policy.policy_id().clone(),
            session_id,
            evidence,
        }
    }

    /// Returns the core authentication [`Decision`].
    #[must_use]
    pub const fn decision(&self) -> &Decision {
        &self.decision
    }

    /// Returns the explicit [`AssuranceLevel`] (`REQ-OFF-001`).
    #[must_use]
    pub const fn assurance(&self) -> AssuranceLevel {
        self.assurance
    }

    /// Returns the identifier and version of the policy applied (`REQ-POL-005`).
    #[must_use]
    pub const fn policy_id(&self) -> &PolicyId {
        &self.policy_id
    }

    /// Returns the session identifier (`REQ-VER-004`).
    #[must_use]
    pub const fn session_id(&self) -> &SessionId {
        &self.session_id
    }

    /// Returns optional technical evidences allowed by [`EvidencePolicy`] (`REQ-VER-004`).
    #[must_use]
    pub const fn evidence(&self) -> Option<&VerificationEvidence> {
        self.evidence.as_ref()
    }
}

#[cfg(test)]
mod tests {
    use super::{EvidencePolicy, SessionId, VerificationOutcome};
    use crate::assurance::AssuranceLevel;
    use crate::policy::{PolicyId, ThresholdPolicy};
    use crate::signals::{
        DeviceRiskAssessment, LivenessAssessment, LivenessMode, QualityAssessment, Score,
        SignalOrigin, Similarity, SimilaritySignal, VerificationSignals,
    };

    #[test]
    fn outcome_filters_evidence_and_records_policy_and_assurance() {
        let pid = PolicyId::new("poc-ref", "0.1.0").unwrap();
        let policy = ThresholdPolicy::placeholder_defaults(pid.clone());
        let session = SessionId::new("sess-123").unwrap();

        let signals = VerificationSignals::new(
            QualityAssessment::new(Score::new(0.9).unwrap(), vec![], SignalOrigin::Heuristic),
            Some(SimilaritySignal::new(
                Similarity::new(0.88).unwrap(),
                SignalOrigin::Heuristic,
            )),
            Some(LivenessAssessment::new(
                LivenessMode::Passive,
                Score::new(0.92).unwrap(),
                SignalOrigin::Heuristic,
            )),
            Some(DeviceRiskAssessment::new(
                Score::new(0.05).unwrap(),
                vec![],
                SignalOrigin::Platform,
            )),
        );

        let minimal = VerificationOutcome::evaluate(
            &policy,
            &signals,
            AssuranceLevel::OfflineUnattested,
            session.clone(),
            &EvidencePolicy::default(),
        );
        assert!(minimal.decision().is_approved());
        assert_eq!(minimal.assurance(), AssuranceLevel::OfflineUnattested);
        assert_eq!(minimal.policy_id(), &pid);
        assert_eq!(minimal.session_id().as_str(), "sess-123");
        assert!(minimal.evidence().is_none());

        let partial_policy = EvidencePolicy {
            include_quality: true,
            include_similarity: false,
            include_liveness: true,
            include_device_risk: false,
        };
        let with_evidence = VerificationOutcome::evaluate(
            &policy,
            &signals,
            AssuranceLevel::OfflineAttested,
            session,
            &partial_policy,
        );
        let ev = with_evidence.evidence().unwrap();
        assert!(ev.quality.is_some());
        assert!(ev.similarity.is_none());
        assert!(ev.liveness.is_some());
        assert!(ev.device_risk.is_none());
    }
}
