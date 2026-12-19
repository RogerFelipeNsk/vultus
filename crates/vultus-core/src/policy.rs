//! Authentication decision policies and core approval invariants
//! (`REQ-POL-001`, `REQ-POL-002`, `REQ-POL-003`, `REQ-POL-004`, `REQ-POL-005`).

use core::fmt;

use crate::error::{Error, ErrorCode};
use crate::signals::{QualityGate, Score, Similarity, VerificationSignals};

/// Policy identifier and version recorded on every decision outcome (`REQ-POL-005`).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct PolicyId {
    id: String,
    version: String,
}

impl PolicyId {
    /// Creates a validated [`PolicyId`] with non-empty `id` and `version`.
    ///
    /// # Errors
    ///
    /// Returns [`ErrorCode::InvalidPolicyConfig`] if `id` or `version` is empty.
    pub fn new(id: impl Into<String>, version: impl Into<String>) -> Result<Self, Error> {
        let id = id.into();
        let version = version.into();
        if id.trim().is_empty() || version.trim().is_empty() {
            return Err(Error::new(
                ErrorCode::InvalidPolicyConfig,
                "identificador e versão da política não podem ser vazios",
            ));
        }
        Ok(Self { id, version })
    }

    /// Returns the policy identifier.
    #[must_use]
    pub fn id(&self) -> &str {
        &self.id
    }

    /// Returns the policy version.
    #[must_use]
    pub fn version(&self) -> &str {
        &self.version
    }
}

impl fmt::Display for PolicyId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}@{}", self.id, self.version)
    }
}

/// Reason a verification attempt was rejected (`REQ-POL-002`, `REQ-POL-003`).
#[non_exhaustive]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum RejectionReason {
    /// Facial quality failed the configured gate or core quality check (`REQ-VER-003`).
    QualityBelowThreshold,
    /// Facial similarity fell below the configured acceptance floor (`REQ-POL-002`).
    SimilarityBelowThreshold,
    /// Liveness/PAD score fell below the configured threshold (`REQ-LIV-001`).
    LivenessBelowThreshold,
    /// Device risk score exceeded the allowed maximum (`REQ-LIV-007`).
    DeviceRiskAboveThreshold,
    /// One or more required independent signals were absent (`REQ-POL-001`, `REQ-VER-003`).
    MissingRequiredSignal,
    /// Denied by an explicit policy rule.
    PolicyRuleDenied,
}

/// Configured action when signal evaluation yields an inconclusive state (`REQ-POL-003`).
#[non_exhaustive]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum InconclusiveAction {
    /// Request a new capture attempt within configured session limits (`REQ-CAP-007`).
    RetryCapture,
    /// Escalate to an additional step (e.g., active liveness challenge, `REQ-LIV-002`).
    RequireAdditionalStep,
    /// Treat inconclusive outcome as rejection (`REQ-POL-003`).
    Reject,
}

/// Verdict emitted by a [`DecisionPolicy`] before core invariants are applied (`REQ-POL-001`).
///
/// A policy proposes a verdict, but only the core (`evaluate_policy` / `VerificationOutcome::evaluate`)
/// can mint [`Decision::Approved`] after verifying mandatory signal invariants.
#[non_exhaustive]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PolicyVerdict {
    /// Propose approval (only honored if core invariants also hold).
    Approve,
    /// Reject with an explicit reason.
    Reject(RejectionReason),
    /// Inconclusive outcome with configured follow-up action.
    Inconclusive(InconclusiveAction),
}

/// Unforgeable non-clonable token minted exclusively by core invariant evaluation (`REQ-POL-001`).
#[derive(Debug, PartialEq, Eq)]
pub struct ApprovalProof {
    _private: (),
}

/// Final authentication decision produced exclusively by core policy evaluation (`REQ-POL-001`,
/// `REQ-POL-002`, `REQ-POL-003`).
///
/// Intentionally does not implement `Copy` or `Clone`, and [`Decision::Approved`] cannot be
/// constructed outside `vultus-core`:
///
/// ```compile_fail
/// use vultus_core::policy::{ApprovalProof, Decision};
///
/// let _forged = Decision::Approved(ApprovalProof { _private: () });
/// ```
#[non_exhaustive]
#[derive(Debug, PartialEq, Eq)]
pub enum Decision {
    /// Approved after both policy rules and core multi-signal invariants succeeded.
    Approved(ApprovalProof),
    /// Rejected due to failed threshold, risk, or missing required signal.
    Rejected(RejectionReason),
    /// Inconclusive outcome requiring retry, additional step, or rejection (`REQ-POL-003`).
    Inconclusive(InconclusiveAction),
}

impl Decision {
    /// Returns `true` if the decision is [`Decision::Approved`].
    #[must_use]
    pub const fn is_approved(&self) -> bool {
        matches!(self, Self::Approved(_))
    }

    /// Returns `true` if the decision is [`Decision::Rejected`].
    #[must_use]
    pub const fn is_rejected(&self) -> bool {
        matches!(self, Self::Rejected(_))
    }

    /// Returns `true` if the decision is [`Decision::Inconclusive`].
    #[must_use]
    pub const fn is_inconclusive(&self) -> bool {
        matches!(self, Self::Inconclusive(_))
    }

    /// Returns the rejection reason if this decision is [`Decision::Rejected`].
    #[must_use]
    pub const fn rejection_reason(&self) -> Option<RejectionReason> {
        match self {
            Self::Rejected(reason) => Some(*reason),
            Self::Approved(_) | Self::Inconclusive(_) => None,
        }
    }

    /// Returns the follow-up action if this decision is [`Decision::Inconclusive`].
    #[must_use]
    pub const fn inconclusive_action(&self) -> Option<InconclusiveAction> {
        match self {
            Self::Inconclusive(action) => Some(*action),
            Self::Approved(_) | Self::Rejected(_) => None,
        }
    }
}

/// Declared minimum approval floors enforced by the core when a [`DecisionPolicy`] proposes
/// [`PolicyVerdict::Approve`] (`REQ-POL-001`, `REQ-POL-002`).
///
/// Degenerate floors (`quality <= 0.0`, `min_similarity <= 0.0`, or `min_liveness <= 0.0`) are
/// rejected at construction time with [`ErrorCode::InvalidPolicyConfig`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ApprovalFloor {
    quality: QualityGate,
    min_similarity: Similarity,
    min_liveness: Score,
}

impl ApprovalFloor {
    /// Creates a validated [`ApprovalFloor`] rejecting degenerate zero/non-positive floors.
    ///
    /// # Errors
    ///
    /// Returns [`ErrorCode::InvalidPolicyConfig`] if `quality.min_score() <= 0.0`,
    /// `min_similarity <= 0.0`, or `min_liveness <= 0.0`.
    pub fn new(
        quality: QualityGate,
        min_similarity: Similarity,
        min_liveness: Score,
    ) -> Result<Self, Error> {
        if quality.min_score().value() <= 0.0 {
            return Err(Error::new(
                ErrorCode::InvalidPolicyConfig,
                "piso mínimo de qualidade em ApprovalFloor deve ser > 0.0",
            ));
        }
        if min_similarity.value() <= 0.0 {
            return Err(Error::new(
                ErrorCode::InvalidPolicyConfig,
                "piso mínimo de similaridade em ApprovalFloor deve ser > 0.0",
            ));
        }
        if min_liveness.value() <= 0.0 {
            return Err(Error::new(
                ErrorCode::InvalidPolicyConfig,
                "piso mínimo de liveness em ApprovalFloor deve ser > 0.0",
            ));
        }
        Ok(Self {
            quality,
            min_similarity,
            min_liveness,
        })
    }

    /// Returns the declared quality gate floor.
    #[must_use]
    pub const fn quality(&self) -> QualityGate {
        self.quality
    }

    /// Returns the declared minimum facial similarity floor.
    #[must_use]
    pub const fn min_similarity(&self) -> Similarity {
        self.min_similarity
    }

    /// Returns the declared minimum liveness score floor.
    #[must_use]
    pub const fn min_liveness(&self) -> Score {
        self.min_liveness
    }
}

/// Trait implemented by configurable authentication decision policies (`REQ-POL-001`, `REQ-POL-002`).
///
/// # Trust model (`REQ-POL-001`, `REQ-POL-005`)
///
/// Policy implementations live in integrator-controlled code. The core does not validate whether
/// chosen threshold values are empirically calibrated (`REQ-POL-004`), but it guarantees that any
/// approved decision is **consistent with the policy's declared and auditable [`ApprovalFloor`]
/// and [`PolicyId`]**: a policy cannot approve when a mandatory signal is absent or falls below
/// the floor it declares.
pub trait DecisionPolicy {
    /// Returns identifier and version of this policy (`REQ-POL-005`).
    fn policy_id(&self) -> &PolicyId;

    /// Returns the declared minimum approval floors enforced by [`evaluate_policy`].
    fn approval_floor(&self) -> &ApprovalFloor;

    /// Evaluates verification signals and proposes a [`PolicyVerdict`].
    fn evaluate(&self, signals: &VerificationSignals) -> PolicyVerdict;
}

/// Evaluates `policy` against `signals` while enforcing core non-bypassable invariants against
/// `policy.approval_floor()` (`REQ-POL-001`, `REQ-VER-003`).
///
/// Even if a policy returns [`PolicyVerdict::Approve`], this function rejects unless:
/// - quality satisfies `floor.quality()` (`QualityGate::is_satisfied`),
/// - similarity signal is present and `>= floor.min_similarity()`, and
/// - liveness signal is present and `>= floor.min_liveness()`.
#[must_use]
pub fn evaluate_policy<P: DecisionPolicy + ?Sized>(
    policy: &P,
    signals: &VerificationSignals,
) -> Decision {
    match policy.evaluate(signals) {
        PolicyVerdict::Approve => {
            let floor = policy.approval_floor();
            if !floor.quality().is_satisfied(signals.quality()) {
                return Decision::Rejected(RejectionReason::QualityBelowThreshold);
            }
            let Some(sim) = signals.similarity() else {
                return Decision::Rejected(RejectionReason::MissingRequiredSignal);
            };
            if sim.similarity().value() < floor.min_similarity().value() {
                return Decision::Rejected(RejectionReason::SimilarityBelowThreshold);
            }
            let Some(liveness) = signals.liveness() else {
                return Decision::Rejected(RejectionReason::MissingRequiredSignal);
            };
            if liveness.score().value() < floor.min_liveness().value() {
                return Decision::Rejected(RejectionReason::LivenessBelowThreshold);
            }
            Decision::Approved(ApprovalProof { _private: () })
        }
        PolicyVerdict::Reject(reason) => Decision::Rejected(reason),
        PolicyVerdict::Inconclusive(action) => Decision::Inconclusive(action),
    }
}

/// Configuration for the reference [`ThresholdPolicy`] (`REQ-POL-002`, `REQ-POL-003`, `REQ-POL-004`).
#[derive(Debug, Clone, PartialEq)]
pub struct ThresholdPolicyConfig {
    /// Policy identifier and version (`REQ-POL-005`).
    pub policy_id: PolicyId,
    /// Minimum facial quality score applied via [`QualityGate`].
    pub min_quality: Score,
    /// Minimum similarity score required for approval.
    pub min_similarity: Similarity,
    /// Minimum liveness score required for approval.
    pub min_liveness: Score,
    /// Maximum acceptable device risk score (`0.0` = low risk, `1.0` = high risk).
    pub max_device_risk: Score,
    /// Optional lower bound `[floor, min_similarity)` yielding [`Decision::Inconclusive`].
    pub inconclusive_similarity_floor: Option<Similarity>,
    /// Action taken when similarity falls into the inconclusive band (`REQ-POL-003`).
    pub inconclusive_action: InconclusiveAction,
    /// Action taken when an optional missing signal is not configured as hard-required.
    pub missing_signal_action: InconclusiveAction,
    /// If `true`, missing liveness immediately rejects instead of returning inconclusive.
    pub require_liveness: bool,
    /// If `true`, missing device risk immediately rejects instead of returning inconclusive.
    pub require_device_risk: bool,
}

/// Reference threshold-based policy combining quality, similarity, liveness, and device risk
/// (`REQ-POL-002`, `REQ-POL-003`, `REQ-POL-004`).
///
/// Missing signals never approve by omission.
#[derive(Debug, Clone, PartialEq)]
pub struct ThresholdPolicy {
    config: ThresholdPolicyConfig,
    approval_floor: ApprovalFloor,
}

impl ThresholdPolicy {
    /// Creates a validated [`ThresholdPolicy`].
    ///
    /// # Errors
    ///
    /// Returns [`ErrorCode::InvalidPolicyConfig`] if `inconclusive_similarity_floor` exceeds
    /// `min_similarity` or if the derived [`ApprovalFloor`] contains degenerate thresholds.
    pub fn new(config: ThresholdPolicyConfig) -> Result<Self, Error> {
        if let Some(floor) = config.inconclusive_similarity_floor
            && floor.value() > config.min_similarity.value()
        {
            return Err(Error::new(
                ErrorCode::InvalidPolicyConfig,
                "inconclusive_similarity_floor não pode ser maior que min_similarity",
            ));
        }
        let approval_floor = ApprovalFloor::new(
            QualityGate::new(config.min_quality),
            config.min_similarity,
            config.min_liveness,
        )?;
        Ok(Self {
            config,
            approval_floor,
        })
    }

    /// Creates a policy populated with uncalibrated placeholder thresholds (`REQ-POL-004`).
    ///
    /// **Important (`REQ-POL-004`):** Placeholder thresholds are for `PoC` plumbing/tests only and
    /// MUST NOT be published as definitive production defaults without empirical calibration.
    #[must_use]
    pub fn placeholder_defaults(policy_id: PolicyId) -> Self {
        let min_quality = Score(0.70);
        let min_similarity = Similarity(0.60);
        let min_liveness = Score(0.70);
        Self {
            config: ThresholdPolicyConfig {
                policy_id,
                min_quality,
                min_similarity,
                min_liveness,
                max_device_risk: Score(0.40),
                inconclusive_similarity_floor: Some(Similarity(0.45)),
                inconclusive_action: InconclusiveAction::RetryCapture,
                missing_signal_action: InconclusiveAction::RequireAdditionalStep,
                require_liveness: false,
                require_device_risk: false,
            },
            approval_floor: ApprovalFloor {
                quality: QualityGate::new(min_quality),
                min_similarity,
                min_liveness,
            },
        }
    }

    /// Returns the active threshold configuration.
    #[must_use]
    pub const fn config(&self) -> &ThresholdPolicyConfig {
        &self.config
    }
}

impl DecisionPolicy for ThresholdPolicy {
    fn policy_id(&self) -> &PolicyId {
        &self.config.policy_id
    }

    fn approval_floor(&self) -> &ApprovalFloor {
        &self.approval_floor
    }

    fn evaluate(&self, signals: &VerificationSignals) -> PolicyVerdict {
        if !self
            .approval_floor
            .quality()
            .is_satisfied(signals.quality())
        {
            return PolicyVerdict::Reject(RejectionReason::QualityBelowThreshold);
        }

        let Some(sim_signal) = signals.similarity() else {
            return if self.config.missing_signal_action == InconclusiveAction::Reject {
                PolicyVerdict::Reject(RejectionReason::MissingRequiredSignal)
            } else {
                PolicyVerdict::Inconclusive(self.config.missing_signal_action)
            };
        };

        let Some(liveness) = signals.liveness() else {
            return if self.config.require_liveness {
                PolicyVerdict::Reject(RejectionReason::MissingRequiredSignal)
            } else {
                PolicyVerdict::Inconclusive(self.config.missing_signal_action)
            };
        };

        let Some(device_risk) = signals.device_risk() else {
            return if self.config.require_device_risk {
                PolicyVerdict::Reject(RejectionReason::MissingRequiredSignal)
            } else {
                PolicyVerdict::Inconclusive(self.config.missing_signal_action)
            };
        };

        if device_risk.risk_score().value() > self.config.max_device_risk.value() {
            return PolicyVerdict::Reject(RejectionReason::DeviceRiskAboveThreshold);
        }

        if liveness.score().value() < self.approval_floor.min_liveness().value() {
            return PolicyVerdict::Reject(RejectionReason::LivenessBelowThreshold);
        }

        let sim = sim_signal.similarity().value();
        if sim < self.approval_floor.min_similarity().value() {
            if let Some(floor) = self.config.inconclusive_similarity_floor
                && sim >= floor.value()
            {
                return PolicyVerdict::Inconclusive(self.config.inconclusive_action);
            }
            return PolicyVerdict::Reject(RejectionReason::SimilarityBelowThreshold);
        }

        PolicyVerdict::Approve
    }
}

#[cfg(test)]
mod tests {
    use super::{
        ApprovalFloor, Decision, DecisionPolicy, InconclusiveAction, PolicyId, PolicyVerdict,
        RejectionReason, ThresholdPolicy, ThresholdPolicyConfig, evaluate_policy,
    };
    use crate::capture::CaptureIssue;
    use crate::error::ErrorCode;
    use crate::signals::{
        DeviceRiskAssessment, LivenessAssessment, LivenessMode, QualityAssessment, QualityGate,
        Score, SignalOrigin, Similarity, SimilaritySignal, VerificationSignals,
    };

    fn good_quality() -> QualityAssessment {
        QualityAssessment::new(Score::new(0.9).unwrap(), vec![], SignalOrigin::Heuristic)
    }

    fn good_similarity() -> SimilaritySignal {
        SimilaritySignal::new(Similarity::new(0.85).unwrap(), SignalOrigin::Heuristic)
    }

    fn good_liveness() -> LivenessAssessment {
        LivenessAssessment::new(
            LivenessMode::Passive,
            Score::new(0.9).unwrap(),
            SignalOrigin::Heuristic,
        )
    }

    fn low_risk() -> DeviceRiskAssessment {
        DeviceRiskAssessment::new(Score::new(0.1).unwrap(), vec![], SignalOrigin::Platform)
    }

    #[test]
    fn threshold_policy_never_approves_missing_signals() {
        let pid = PolicyId::new("default", "0.1.0").unwrap();
        let policy = ThresholdPolicy::placeholder_defaults(pid);

        // Missing liveness -> Inconclusive(RequireAdditionalStep), never Approved
        let no_liveness = VerificationSignals::new(
            good_quality(),
            Some(good_similarity()),
            None,
            Some(low_risk()),
        );
        let dec = evaluate_policy(&policy, &no_liveness);
        assert_eq!(
            dec.inconclusive_action(),
            Some(InconclusiveAction::RequireAdditionalStep)
        );

        // Missing similarity -> Inconclusive(RequireAdditionalStep)
        let no_sim = VerificationSignals::new(
            good_quality(),
            None,
            Some(good_liveness()),
            Some(low_risk()),
        );
        assert!(evaluate_policy(&policy, &no_sim).is_inconclusive());

        // Missing device_risk -> Inconclusive(RequireAdditionalStep)
        let no_risk = VerificationSignals::new(
            good_quality(),
            Some(good_similarity()),
            Some(good_liveness()),
            None,
        );
        assert!(evaluate_policy(&policy, &no_risk).is_inconclusive());

        // All 4 present and passing -> Approved
        let all_ok = VerificationSignals::new(
            good_quality(),
            Some(good_similarity()),
            Some(good_liveness()),
            Some(low_risk()),
        );
        assert!(evaluate_policy(&policy, &all_ok).is_approved());
    }

    #[test]
    fn threshold_policy_rejects_and_applies_inconclusive_band() {
        let pid = PolicyId::new("strict", "1.0.0").unwrap();
        let mut cfg = ThresholdPolicy::placeholder_defaults(pid).config().clone();
        cfg.require_liveness = true;
        let policy = ThresholdPolicy::new(cfg).unwrap();

        let no_liveness = VerificationSignals::new(
            good_quality(),
            Some(good_similarity()),
            None,
            Some(low_risk()),
        );
        assert_eq!(
            evaluate_policy(&policy, &no_liveness).rejection_reason(),
            Some(RejectionReason::MissingRequiredSignal)
        );

        let mid_sim = VerificationSignals::new(
            good_quality(),
            Some(SimilaritySignal::new(
                Similarity::new(0.50).unwrap(),
                SignalOrigin::Heuristic,
            )),
            Some(good_liveness()),
            Some(low_risk()),
        );
        assert_eq!(
            evaluate_policy(&policy, &mid_sim).inconclusive_action(),
            Some(InconclusiveAction::RetryCapture)
        );

        let high_risk = VerificationSignals::new(
            good_quality(),
            Some(good_similarity()),
            Some(good_liveness()),
            Some(DeviceRiskAssessment::new(
                Score::new(0.95).unwrap(),
                vec![],
                SignalOrigin::Platform,
            )),
        );
        assert_eq!(
            evaluate_policy(&policy, &high_risk).rejection_reason(),
            Some(RejectionReason::DeviceRiskAboveThreshold)
        );
    }

    #[test]
    fn invalid_threshold_config_is_rejected() {
        let pid = PolicyId::new("bad", "1.0.0").unwrap();
        let cfg = ThresholdPolicyConfig {
            policy_id: pid,
            min_quality: Score::new(0.7).unwrap(),
            min_similarity: Similarity::new(0.5).unwrap(),
            min_liveness: Score::new(0.7).unwrap(),
            max_device_risk: Score::new(0.4).unwrap(),
            inconclusive_similarity_floor: Some(Similarity::new(0.6).unwrap()),
            inconclusive_action: InconclusiveAction::RetryCapture,
            missing_signal_action: InconclusiveAction::RequireAdditionalStep,
            require_liveness: false,
            require_device_risk: false,
        };
        assert!(ThresholdPolicy::new(cfg).is_err());
    }

    #[test]
    fn approval_floor_rejects_degenerate_values() {
        let ok_q = QualityGate::new(Score::new(0.7).unwrap());
        let ok_sim = Similarity::new(0.6).unwrap();
        let ok_live = Score::new(0.7).unwrap();

        let zero_q =
            ApprovalFloor::new(QualityGate::new(Score::new(0.0).unwrap()), ok_sim, ok_live);
        assert_eq!(zero_q.unwrap_err().code(), ErrorCode::InvalidPolicyConfig);

        let zero_sim = ApprovalFloor::new(ok_q, Similarity::new(0.0).unwrap(), ok_live);
        assert_eq!(zero_sim.unwrap_err().code(), ErrorCode::InvalidPolicyConfig);

        let neg_sim = ApprovalFloor::new(ok_q, Similarity::new(-0.5).unwrap(), ok_live);
        assert_eq!(neg_sim.unwrap_err().code(), ErrorCode::InvalidPolicyConfig);

        let zero_live = ApprovalFloor::new(ok_q, ok_sim, Score::new(0.0).unwrap());
        assert_eq!(
            zero_live.unwrap_err().code(),
            ErrorCode::InvalidPolicyConfig
        );

        let valid = ApprovalFloor::new(ok_q, ok_sim, ok_live).unwrap();
        assert_eq!(valid.quality(), ok_q);
        assert_eq!(valid.min_similarity(), ok_sim);
        assert_eq!(valid.min_liveness(), ok_live);
    }

    #[test]
    fn core_invariant_blocks_dishonest_policy_approve() {
        struct AlwaysApprove {
            id: PolicyId,
            floor: ApprovalFloor,
        }
        impl DecisionPolicy for AlwaysApprove {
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

        let policy = AlwaysApprove {
            id: PolicyId::new("rogue", "1.0.0").unwrap(),
            floor: ApprovalFloor::new(
                QualityGate::new(Score::new(0.7).unwrap()),
                Similarity::new(0.6).unwrap(),
                Score::new(0.7).unwrap(),
            )
            .unwrap(),
        };
        let bad_quality = QualityAssessment::new(
            Score::new(0.9).unwrap(),
            vec![CaptureIssue::MultipleFaces],
            SignalOrigin::Heuristic,
        );
        let signals = VerificationSignals::new(
            bad_quality,
            Some(good_similarity()),
            Some(good_liveness()),
            None,
        );
        let dec = evaluate_policy(&policy, &signals);
        assert_eq!(
            dec,
            Decision::Rejected(RejectionReason::QualityBelowThreshold)
        );
    }
}
