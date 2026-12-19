//! Typed verification signals separated from authentication decisions (`REQ-VER-003`, `REQ-POL-002`).

use crate::capture::CaptureIssue;
use crate::error::{Error, ErrorCode};
use crate::model::ModelId;

/// Normalized confidence/quality score constrained to `[0.0, 1.0]` (`REQ-VER-003`).
///
/// Distinct from [`Similarity`] so scores and similarity values cannot be conflated by type.
#[derive(Debug, Clone, Copy, PartialEq, PartialOrd)]
pub struct Score(pub(crate) f32);

impl Score {
    /// Creates a [`Score`] validated to be finite and within `[0.0, 1.0]`.
    ///
    /// # Errors
    ///
    /// Returns [`ErrorCode::InvalidSignalValue`] if `value` is `NaN`, infinite, `< 0.0`, or `> 1.0`.
    pub fn new(value: f32) -> Result<Self, Error> {
        if !value.is_finite() || !(0.0..=1.0).contains(&value) {
            return Err(Error::new(
                ErrorCode::InvalidSignalValue,
                format!("Score fora do intervalo [0.0, 1.0]: {value}"),
            ));
        }
        Ok(Self(value))
    }

    /// Returns the underlying `f32` value in `[0.0, 1.0]`.
    #[must_use]
    pub const fn value(self) -> f32 {
        self.0
    }
}

/// Cosine similarity value constrained to `[-1.0, 1.0]` (`REQ-POL-001`, `REQ-VER-003`).
///
/// Intentionally distinct from [`Score`] and from `policy::Decision`: there is no conversion
/// from `Similarity` to an authentication decision (`REQ-POL-001`).
///
/// ```compile_fail
/// use vultus_core::policy::Decision;
/// use vultus_core::signals::Similarity;
///
/// let sim = Similarity::new(0.99).unwrap();
/// let _decision: Decision = sim.into();
/// ```
#[derive(Debug, Clone, Copy, PartialEq, PartialOrd)]
pub struct Similarity(pub(crate) f32);

impl Similarity {
    /// Creates a [`Similarity`] validated to be finite and within `[-1.0, 1.0]`.
    ///
    /// # Errors
    ///
    /// Returns [`ErrorCode::InvalidSignalValue`] if `value` is `NaN`, infinite, `< -1.0`, or `> 1.0`.
    pub fn new(value: f32) -> Result<Self, Error> {
        if !value.is_finite() || !(-1.0..=1.0).contains(&value) {
            return Err(Error::new(
                ErrorCode::InvalidSignalValue,
                format!("Similarity fora do intervalo [-1.0, 1.0]: {value}"),
            ));
        }
        Ok(Self(value))
    }

    /// Returns the underlying `f32` value in `[-1.0, 1.0]`.
    #[must_use]
    pub const fn value(self) -> f32 {
        self.0
    }
}

/// Provenance of an evaluated signal (`REQ-VER-003`, `REQ-POL-002`).
#[non_exhaustive]
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SignalOrigin {
    /// Produced by an ML model identified by [`ModelId`].
    Model(ModelId),
    /// Produced by native platform/OS inspection (e.g., root/jailbreak/emulator checks).
    Platform,
    /// Produced by deterministic non-ML heuristics.
    Heuristic,
}

/// Facial quality assessment signal carrying score, detected issues, and origin (`REQ-VER-003`,
/// `REQ-ENR-002`).
///
/// Approval is never a caller-supplied boolean; it is evaluated by [`QualityGate`].
#[derive(Debug, Clone, PartialEq)]
pub struct QualityAssessment {
    score: Score,
    issues: Vec<CaptureIssue>,
    origin: SignalOrigin,
}

impl QualityAssessment {
    /// Creates a [`QualityAssessment`] from a validated [`Score`], detected issues, and origin.
    #[must_use]
    pub const fn new(score: Score, issues: Vec<CaptureIssue>, origin: SignalOrigin) -> Self {
        Self {
            score,
            issues,
            origin,
        }
    }

    /// Returns the quality score in `[0.0, 1.0]`.
    #[must_use]
    pub const fn score(&self) -> Score {
        self.score
    }

    /// Returns any capture issues found during quality assessment.
    #[must_use]
    pub fn issues(&self) -> &[CaptureIssue] {
        &self.issues
    }

    /// Returns the provenance of this quality signal.
    #[must_use]
    pub const fn origin(&self) -> &SignalOrigin {
        &self.origin
    }
}

/// Core quality gate enforcing both minimum score and absence of capture issues (`REQ-ENR-002`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct QualityGate {
    min_score: Score,
}

impl QualityGate {
    /// Creates a quality gate requiring `assessment.score() >= min_score` and empty `issues`.
    #[must_use]
    pub const fn new(min_score: Score) -> Self {
        Self { min_score }
    }

    /// Returns the minimum required quality score.
    #[must_use]
    pub const fn min_score(self) -> Score {
        self.min_score
    }

    /// Returns `true` if and only if `score >= min_score` and no [`CaptureIssue`] is present.
    #[must_use]
    pub fn is_satisfied(&self, assessment: &QualityAssessment) -> bool {
        assessment.score().value() >= self.min_score.value() && assessment.issues().is_empty()
    }
}

/// Liveness evaluation mode (`REQ-LIV-001`, `REQ-LIV-002`).
#[non_exhaustive]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum LivenessMode {
    /// Passive presentation attack detection (`REQ-LIV-001`).
    Passive,
    /// Active interactive challenge (`REQ-LIV-002`, `REQ-LIV-003`).
    Active,
}

/// Presentation attack / liveness signal (`REQ-VER-003`, `REQ-LIV-001`, `REQ-LIV-002`).
#[derive(Debug, Clone, PartialEq)]
pub struct LivenessAssessment {
    mode: LivenessMode,
    score: Score,
    origin: SignalOrigin,
}

impl LivenessAssessment {
    /// Creates a [`LivenessAssessment`] with mode, score (`1.0` = live), and origin.
    #[must_use]
    pub const fn new(mode: LivenessMode, score: Score, origin: SignalOrigin) -> Self {
        Self {
            mode,
            score,
            origin,
        }
    }

    /// Returns the liveness evaluation mode.
    #[must_use]
    pub const fn mode(&self) -> LivenessMode {
        self.mode
    }

    /// Returns the liveness confidence score in `[0.0, 1.0]`.
    #[must_use]
    pub const fn score(&self) -> Score {
        self.score
    }

    /// Returns the signal origin.
    #[must_use]
    pub const fn origin(&self) -> &SignalOrigin {
        &self.origin
    }
}

/// Device integrity and capture pipeline risk indicators (`REQ-LIV-005`, `REQ-LIV-007`).
#[non_exhaustive]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum DeviceRiskFlag {
    /// Root (Android) or jailbreak (iOS) indicators detected (`REQ-LIV-007`).
    RootOrJailbreak,
    /// Execution inside an emulator/simulator detected (`REQ-LIV-007`).
    Emulator,
    /// Virtual camera or frame injection suspected (`REQ-LIV-005`).
    VirtualCameraSuspected,
    /// Runtime hooking or tampering suspected (`REQ-SEC-006`).
    HookingSuspected,
}

/// Structured device risk signal where `0.0` indicates lowest observed risk and `1.0` highest
/// (`REQ-VER-003`, `REQ-LIV-007`).
#[derive(Debug, Clone, PartialEq)]
pub struct DeviceRiskAssessment {
    risk_score: Score,
    flags: Vec<DeviceRiskFlag>,
    origin: SignalOrigin,
}

impl DeviceRiskAssessment {
    /// Creates a [`DeviceRiskAssessment`] (`risk_score` in `[0.0, 1.0]`, `0.0` = low risk).
    #[must_use]
    pub const fn new(risk_score: Score, flags: Vec<DeviceRiskFlag>, origin: SignalOrigin) -> Self {
        Self {
            risk_score,
            flags,
            origin,
        }
    }

    /// Returns the normalized device risk score (`0.0` = low risk, `1.0` = maximum risk).
    #[must_use]
    pub const fn risk_score(&self) -> Score {
        self.risk_score
    }

    /// Returns detected device risk flags.
    #[must_use]
    pub fn flags(&self) -> &[DeviceRiskFlag] {
        &self.flags
    }

    /// Returns the signal origin.
    #[must_use]
    pub const fn origin(&self) -> &SignalOrigin {
        &self.origin
    }
}

/// Facial similarity signal paired with its producing extractor [`SignalOrigin`] (`REQ-VER-003`).
#[derive(Debug, Clone, PartialEq)]
pub struct SimilaritySignal {
    similarity: Similarity,
    origin: SignalOrigin,
}

impl SimilaritySignal {
    /// Creates a [`SimilaritySignal`] recording the [`Similarity`] and producing origin.
    #[must_use]
    pub const fn new(similarity: Similarity, origin: SignalOrigin) -> Self {
        Self { similarity, origin }
    }

    /// Returns the measured similarity value.
    #[must_use]
    pub const fn similarity(&self) -> Similarity {
        self.similarity
    }

    /// Returns the provenance of the similarity comparison.
    #[must_use]
    pub const fn origin(&self) -> &SignalOrigin {
        &self.origin
    }
}

/// Bundle of independent verification signals passed to policy evaluation (`REQ-VER-003`,
/// `REQ-POL-001`, `REQ-POL-002`).
#[derive(Debug, Clone, PartialEq)]
pub struct VerificationSignals {
    quality: QualityAssessment,
    similarity: Option<SimilaritySignal>,
    liveness: Option<LivenessAssessment>,
    device_risk: Option<DeviceRiskAssessment>,
}

impl VerificationSignals {
    /// Constructs a [`VerificationSignals`] bundle requiring explicit slots for all four signals.
    #[must_use]
    pub const fn new(
        quality: QualityAssessment,
        similarity: Option<SimilaritySignal>,
        liveness: Option<LivenessAssessment>,
        device_risk: Option<DeviceRiskAssessment>,
    ) -> Self {
        Self {
            quality,
            similarity,
            liveness,
            device_risk,
        }
    }

    /// Returns the facial quality assessment.
    #[must_use]
    pub const fn quality(&self) -> &QualityAssessment {
        &self.quality
    }

    /// Returns the optional facial similarity signal.
    #[must_use]
    pub const fn similarity(&self) -> Option<&SimilaritySignal> {
        self.similarity.as_ref()
    }

    /// Returns the optional liveness/PAD signal.
    #[must_use]
    pub const fn liveness(&self) -> Option<&LivenessAssessment> {
        self.liveness.as_ref()
    }

    /// Returns the optional device risk signal.
    #[must_use]
    pub const fn device_risk(&self) -> Option<&DeviceRiskAssessment> {
        self.device_risk.as_ref()
    }
}

#[cfg(test)]
mod tests {
    use super::{QualityAssessment, QualityGate, Score, SignalOrigin, Similarity};
    use crate::capture::CaptureIssue;
    use crate::error::ErrorCode;

    #[test]
    fn score_rejects_out_of_range_and_non_finite() {
        assert!(Score::new(0.0).is_ok());
        assert!(Score::new(1.0).is_ok());
        assert!(Score::new(0.5).is_ok());

        for bad in [-0.001, 1.001, f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
            let err = Score::new(bad).unwrap_err();
            assert_eq!(err.code(), ErrorCode::InvalidSignalValue);
        }
    }

    #[test]
    fn similarity_rejects_out_of_range_and_non_finite() {
        assert!(Similarity::new(-1.0).is_ok());
        assert!(Similarity::new(1.0).is_ok());

        for bad in [-1.001, 1.001, f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
            assert_eq!(
                Similarity::new(bad).unwrap_err().code(),
                ErrorCode::InvalidSignalValue
            );
        }
    }

    #[test]
    fn quality_gate_requires_threshold_and_zero_issues() {
        let gate = QualityGate::new(Score::new(0.75).unwrap());

        let clean =
            QualityAssessment::new(Score::new(0.8).unwrap(), vec![], SignalOrigin::Heuristic);
        assert!(gate.is_satisfied(&clean));

        let low =
            QualityAssessment::new(Score::new(0.74).unwrap(), vec![], SignalOrigin::Heuristic);
        assert!(!gate.is_satisfied(&low));

        let with_issue = QualityAssessment::new(
            Score::new(0.95).unwrap(),
            vec![CaptureIssue::EyesClosed],
            SignalOrigin::Heuristic,
        );
        assert!(!gate.is_satisfied(&with_issue));
    }
}
