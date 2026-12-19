//! Capture guidance issues, session states, and retry/timeout configuration (`REQ-CAP-004`, `REQ-CAP-006`, `REQ-CAP-007`, `REQ-CAP-008`).

use crate::error::{Error, ErrorCode};

/// Default placeholder maximum capture attempts before calibrating per risk profile (`REQ-CAP-007`).
const DEFAULT_MAX_ATTEMPTS: u32 = 3;
/// Default placeholder global capture session timeout in milliseconds (`REQ-CAP-008`).
const DEFAULT_SESSION_TIMEOUT_MS: u64 = 30_000;

/// Structured real-time facial capture guidance issues (`REQ-CAP-004`).
#[non_exhaustive]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum CaptureIssue {
    /// Face is outside or clipped by the capture region.
    FaceOutOfFrame,
    /// Face is too close or too far from the camera.
    InadequateDistance,
    /// Ambient or facial lighting is insufficient.
    InsufficientLighting,
    /// Excessive motion or blur detected across frames.
    ExcessiveMotion,
    /// More than one face detected in the capture region.
    MultipleFaces,
    /// Subject's eyes are closed when open eyes are required.
    EyesClosed,
    /// Head pose angle exceeds allowed yaw/pitch/roll bounds.
    InadequateAngle,
    /// Specular glare, glasses reflection, or facial occlusion detected.
    GlareOrOcclusion,
    /// Overall quality score is below the integrator-configured gate; improve image quality and retry.
    QualityBelowThreshold,
}

impl CaptureIssue {
    /// Returns a stable machine-readable guidance code for UI/headless consumers (`REQ-CAP-004`, `REQ-CAP-006`).
    #[must_use]
    pub const fn guidance_code(self) -> &'static str {
        match self {
            Self::FaceOutOfFrame => "FACE_OUT_OF_FRAME",
            Self::InadequateDistance => "INADEQUATE_DISTANCE",
            Self::InsufficientLighting => "INSUFFICIENT_LIGHTING",
            Self::ExcessiveMotion => "EXCESSIVE_MOTION",
            Self::MultipleFaces => "MULTIPLE_FACES",
            Self::EyesClosed => "EYES_CLOSED",
            Self::InadequateAngle => "INADEQUATE_ANGLE",
            Self::GlareOrOcclusion => "GLARE_OR_OCCLUSION",
            Self::QualityBelowThreshold => "QUALITY_BELOW_THRESHOLD",
        }
    }
}

/// Deterministic states of a headless capture session (`REQ-CAP-006`, `REQ-CAP-008`).
#[non_exhaustive]
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CaptureState {
    /// Session initialized and waiting for the first frame.
    Idle,
    /// Actively detecting a face.
    Detecting,
    /// Face present but requiring user correction (`REQ-CAP-004`).
    Guiding(Vec<CaptureIssue>),
    /// Quality criteria satisfied and capture ready.
    Ready,
    /// Frame accepted for downstream template/verification processing.
    Captured,
    /// Session reached configured global timeout (`REQ-CAP-008`).
    TimedOut,
    /// Session exhausted configured maximum attempts (`REQ-CAP-007`).
    AttemptsExhausted,
    /// Session terminated due to an unrecoverable error (`REQ-CAP-009`).
    Failed(ErrorCode),
}

impl CaptureState {
    /// Returns `true` if the session has reached a terminal state.
    #[must_use]
    pub const fn is_terminal(&self) -> bool {
        matches!(
            self,
            Self::Captured | Self::TimedOut | Self::AttemptsExhausted | Self::Failed(_)
        )
    }
}

/// Headless capture events emitted for UI or integrator callbacks (`REQ-CAP-006`).
#[non_exhaustive]
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CaptureEvent {
    /// Session transitioned between states.
    StateChanged {
        /// Previous state.
        from: CaptureState,
        /// New state.
        to: CaptureState,
        /// Caller-supplied monotonic timestamp in nanoseconds.
        timestamp_ns: u64,
    },
    /// Real-time guidance issues were updated (`REQ-CAP-004`).
    IssuesUpdated {
        /// Active guidance issues.
        issues: Vec<CaptureIssue>,
        /// Caller-supplied monotonic timestamp in nanoseconds.
        timestamp_ns: u64,
    },
    /// A capture attempt was recorded against the configured limit (`REQ-CAP-007`).
    AttemptRecorded {
        /// 1-based attempt count after this recording.
        attempt: u32,
        /// Configured maximum attempts.
        max_attempts: u32,
        /// Whether this attempt succeeded.
        accepted: bool,
        /// Caller-supplied monotonic timestamp in nanoseconds.
        timestamp_ns: u64,
    },
    /// Session reached a terminal state (`REQ-CAP-008`).
    SessionEnded {
        /// Terminal state reached.
        state: CaptureState,
        /// Caller-supplied monotonic timestamp in nanoseconds.
        timestamp_ns: u64,
    },
}

/// Retry and timeout configuration for capture sessions (`REQ-CAP-007`, `REQ-CAP-008`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CaptureConfig {
    max_attempts: u32,
    session_timeout_ms: u64,
}

impl CaptureConfig {
    /// Creates a validated capture configuration.
    ///
    /// # Errors
    ///
    /// Returns [`ErrorCode::InvalidCaptureState`] if `max_attempts == 0` or
    /// `session_timeout_ms == 0`.
    pub fn new(max_attempts: u32, session_timeout_ms: u64) -> Result<Self, Error> {
        if max_attempts == 0 {
            return Err(Error::new(
                ErrorCode::InvalidCaptureState,
                "max_attempts deve ser >= 1",
            ));
        }
        if session_timeout_ms == 0 {
            return Err(Error::new(
                ErrorCode::InvalidCaptureState,
                "session_timeout_ms deve ser >= 1",
            ));
        }
        Ok(Self {
            max_attempts,
            session_timeout_ms,
        })
    }

    /// Returns maximum attempts allowed in a session (`REQ-CAP-007`).
    #[must_use]
    pub const fn max_attempts(self) -> u32 {
        self.max_attempts
    }

    /// Returns global session timeout in milliseconds (`REQ-CAP-008`).
    #[must_use]
    pub const fn session_timeout_ms(self) -> u64 {
        self.session_timeout_ms
    }
}

impl Default for CaptureConfig {
    fn default() -> Self {
        Self {
            max_attempts: DEFAULT_MAX_ATTEMPTS,
            session_timeout_ms: DEFAULT_SESSION_TIMEOUT_MS,
        }
    }
}

/// Pure capture session state machine driven by caller-supplied monotonic timestamps
/// (`REQ-CAP-006`, `REQ-CAP-007`, `REQ-CAP-008`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CaptureSession {
    config: CaptureConfig,
    started_at_ns: u64,
    last_timestamp_ns: u64,
    attempts_used: u32,
    state: CaptureState,
}

impl CaptureSession {
    /// Initializes a capture session at `started_at_ns` without reading a system clock.
    #[must_use]
    pub const fn new(config: CaptureConfig, started_at_ns: u64) -> Self {
        Self {
            config,
            started_at_ns,
            last_timestamp_ns: started_at_ns,
            attempts_used: 0,
            state: CaptureState::Idle,
        }
    }

    /// Returns the active capture configuration.
    #[must_use]
    pub const fn config(&self) -> CaptureConfig {
        self.config
    }

    /// Returns the current session state.
    #[must_use]
    pub const fn state(&self) -> &CaptureState {
        &self.state
    }

    /// Returns the number of attempts recorded so far (`REQ-CAP-007`).
    #[must_use]
    pub const fn attempts_used(&self) -> u32 {
        self.attempts_used
    }

    pub(crate) fn set_state(&mut self, state: CaptureState) {
        self.state = state;
    }

    /// Returns `true` if `now_ns` equals or exceeds the session deadline (`REQ-CAP-008`).
    #[must_use]
    pub const fn is_timed_out(&self, now_ns: u64) -> bool {
        let timeout_ns = self.config.session_timeout_ms.saturating_mul(1_000_000);
        now_ns.saturating_sub(self.started_at_ns) >= timeout_ns
    }

    /// Advances the session clock and transitions to [`CaptureState::TimedOut`] if expired
    /// (`REQ-CAP-008`).
    ///
    /// # Errors
    ///
    /// Returns [`ErrorCode::InvalidCaptureState`] if `now_ns` regresses before the previous
    /// monotonic timestamp.
    pub fn advance_time(&mut self, now_ns: u64) -> Result<Option<CaptureEvent>, Error> {
        self.check_monotonic(now_ns)?;
        if self.state.is_terminal() {
            return Ok(None);
        }
        if self.is_timed_out(now_ns) {
            self.state = CaptureState::TimedOut;
            return Ok(Some(CaptureEvent::SessionEnded {
                state: self.state.clone(),
                timestamp_ns: now_ns,
            }));
        }
        Ok(None)
    }

    /// Records a capture attempt, updating state, attempt count, and timeout (`REQ-CAP-006`,
    /// `REQ-CAP-007`, `REQ-CAP-008`).
    ///
    /// # Errors
    ///
    /// Returns [`ErrorCode::InvalidCaptureState`] if `now_ns` regresses or if the session is
    /// already in a terminal state, [`ErrorCode::CaptureTimeout`] if expired, or
    /// [`ErrorCode::CaptureAttemptsExceeded`] if attempts are already exhausted.
    pub fn record_attempt(
        &mut self,
        accepted: bool,
        issues: Vec<CaptureIssue>,
        now_ns: u64,
    ) -> Result<CaptureEvent, Error> {
        self.check_monotonic(now_ns)?;
        if self.state.is_terminal() {
            return Err(Error::new(
                ErrorCode::InvalidCaptureState,
                "sessão de captura já foi encerrada",
            ));
        }

        if self.is_timed_out(now_ns) {
            self.state = CaptureState::TimedOut;
            return Err(Error::new(
                ErrorCode::CaptureTimeout,
                "tempo limite da sessão de captura expirado",
            ));
        }

        if self.attempts_used >= self.config.max_attempts {
            self.state = CaptureState::AttemptsExhausted;
            return Err(Error::new(
                ErrorCode::CaptureAttemptsExceeded,
                "número máximo de tentativas atingido",
            ));
        }

        self.attempts_used += 1;

        if accepted && issues.is_empty() {
            self.state = CaptureState::Captured;
        } else if self.attempts_used >= self.config.max_attempts {
            self.state = CaptureState::AttemptsExhausted;
        } else if issues.is_empty() {
            self.state = CaptureState::Detecting;
        } else {
            self.state = CaptureState::Guiding(issues);
        }

        Ok(CaptureEvent::AttemptRecorded {
            attempt: self.attempts_used,
            max_attempts: self.config.max_attempts,
            accepted: matches!(self.state, CaptureState::Captured),
            timestamp_ns: now_ns,
        })
    }

    fn check_monotonic(&mut self, now_ns: u64) -> Result<(), Error> {
        if now_ns < self.last_timestamp_ns {
            return Err(Error::new(
                ErrorCode::InvalidCaptureState,
                "timestamp monotônico regrediu",
            ));
        }
        self.last_timestamp_ns = now_ns;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::{CaptureConfig, CaptureIssue, CaptureSession, CaptureState};
    use crate::error::ErrorCode;

    #[test]
    fn covers_all_eight_capture_issues() {
        let issues = [
            CaptureIssue::FaceOutOfFrame,
            CaptureIssue::InadequateDistance,
            CaptureIssue::InsufficientLighting,
            CaptureIssue::ExcessiveMotion,
            CaptureIssue::MultipleFaces,
            CaptureIssue::EyesClosed,
            CaptureIssue::InadequateAngle,
            CaptureIssue::GlareOrOcclusion,
        ];
        assert_eq!(issues.len(), 8);
        for issue in issues {
            assert_ne!(issue.guidance_code(), "");
        }
    }

    #[test]
    fn enforces_attempts_and_timeout_deterministically() {
        let cfg = CaptureConfig::new(2, 1_000).unwrap();
        let mut session = CaptureSession::new(cfg, 10_000);

        let ev1 = session
            .record_attempt(false, vec![CaptureIssue::InsufficientLighting], 500_000_000)
            .unwrap();
        assert_eq!(session.attempts_used(), 1);
        assert!(matches!(session.state(), CaptureState::Guiding(_)));
        assert!(format!("{ev1:?}").contains("AttemptRecorded"));

        let ev2 = session.record_attempt(false, vec![], 600_000_000).unwrap();
        assert_eq!(session.attempts_used(), 2);
        assert_eq!(*session.state(), CaptureState::AttemptsExhausted);
        assert!(session.state().is_terminal());
        assert!(format!("{ev2:?}").contains("AttemptRecorded"));

        let mut timed_out = CaptureSession::new(cfg, 0);
        let timeout_err = timed_out
            .record_attempt(true, vec![], 1_000_000_000)
            .unwrap_err();
        assert_eq!(timeout_err.code(), ErrorCode::CaptureTimeout);
        assert_eq!(*timed_out.state(), CaptureState::TimedOut);
    }
}
