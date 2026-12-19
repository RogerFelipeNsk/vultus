//! Deterministic automatic frame selection from precomputed face and quality observations.
//!
//! This module never reads a camera or image, and selecting a frame only makes it available to
//! downstream processing. It does not authenticate, evaluate liveness, enroll, or persist data.
//! (`REQ-CAP-001`, `REQ-CAP-004`, `REQ-CAP-006`)
//!
//! Minimal headless flow, mirrored in `docs/specs/auto-capture.md`:
//!
//! ```
//! use vultus_core::auto_capture::{AutoCaptureSession, CaptureObservation, FrameSelection};
//! use vultus_core::capture::{CaptureConfig, CaptureState};
//! use vultus_core::signals::{QualityAssessment, QualityGate, Score, SignalOrigin};
//!
//! let gate = QualityGate::new(Score::new(0.8)?);
//! let mut capture = AutoCaptureSession::new(CaptureConfig::new(3, 30_000)?, gate, 0);
//! let assessment = QualityAssessment::new(Score::new(0.82)?, vec![], SignalOrigin::Heuristic);
//! let update = capture.observe(CaptureObservation::SingleFace(assessment), 1)?;
//! for event in update.events() {
//!     // Forward state and guidance to a headless observer or UI.
//!     let _ = event;
//! }
//! let FrameSelection::SelectedForProcessing(selection_id) = update.selection().clone() else {
//!     panic!("quality gate should select this frame");
//! };
//! // Send the current frame downstream, then report that selection's result by id.
//! capture.complete_processing(&selection_id, 2)?;
//! assert_eq!(*capture.state(), CaptureState::Captured);
//! # Ok::<(), vultus_core::error::Error>(())
//! ```

use crate::capture::{CaptureConfig, CaptureEvent, CaptureIssue, CaptureSession, CaptureState};
use crate::error::{Error, ErrorCode};
use crate::signals::{QualityAssessment, QualityGate};
use std::fmt;
use std::sync::Arc;

/// Already-computed face observation for one current frame (`REQ-CAP-001`, `REQ-CAP-004`).
///
/// `SingleFace` always carries its quality evaluation, so callers cannot assert approval with a
/// boolean or submit a face observation without the signal required by the configured gate.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub enum CaptureObservation {
    /// No face was found in this frame.
    NoFace,
    /// More than one face was found in this frame.
    MultipleFaces,
    /// Exactly one face was found and its quality was evaluated by the caller's pipeline.
    SingleFace(QualityAssessment),
}

/// Opaque identifier for one selection within its capture session.
/// (`REQ-CAP-001`, `REQ-CAP-006`, `REQ-CAP-007`)
///
/// The identifier contains no frame, score, or biometric data. It is only valid for the session
/// that produced it and must accompany that selection's processing result.
#[derive(Clone)]
#[non_exhaustive]
pub struct SelectionId {
    session_identity: Arc<()>,
    sequence: u64,
}

impl fmt::Debug for SelectionId {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("SelectionId(..)")
    }
}

impl PartialEq for SelectionId {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.session_identity, &other.session_identity)
            && self.sequence == other.sequence
    }
}

impl Eq for SelectionId {}

/// Outcome of observing a frame. `SelectedForProcessing` refers only to this current frame and
/// carries its opaque completion identifier.
/// (`REQ-CAP-001`, `REQ-CAP-006`)
///
/// ```compile_fail
/// use vultus_core::auto_capture::FrameSelection;
/// use vultus_core::policy::Decision;
///
/// let _decision: Decision = FrameSelection::SelectedForProcessing(todo!()).into();
/// ```
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum FrameSelection {
    /// The current observation did not satisfy the configured quality gate.
    None,
    /// The current frame is selected; its id must be supplied with its later processing result.
    SelectedForProcessing(SelectionId),
}

/// Ordered events and current-frame selection produced by one deterministic input.
/// (`REQ-CAP-006`)
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CaptureUpdate {
    events: Vec<CaptureEvent>,
    selection: FrameSelection,
}

impl CaptureUpdate {
    /// Returns this update's events in emission order.
    #[must_use]
    pub fn events(&self) -> &[CaptureEvent] {
        &self.events
    }

    /// Returns whether this call selected its current frame for downstream processing.
    #[must_use]
    pub const fn selection(&self) -> &FrameSelection {
        &self.selection
    }
}

/// Headless automatic capture coordinator driven by caller-supplied monotonic timestamps.
/// (`REQ-CAP-001`, `REQ-CAP-004`, `REQ-CAP-006`, `REQ-CAP-007`, `REQ-CAP-008`)
#[derive(Debug)]
pub struct AutoCaptureSession {
    session: CaptureSession,
    quality_gate: QualityGate,
    active_issues: Vec<CaptureIssue>,
    session_identity: Arc<()>,
    pending_selection: Option<SelectionId>,
    next_selection_id: u64,
}

impl AutoCaptureSession {
    /// Starts a session with existing retry/timeout and quality contracts.
    #[must_use]
    pub fn new(config: CaptureConfig, quality_gate: QualityGate, started_at_ns: u64) -> Self {
        Self {
            session: CaptureSession::new(config, started_at_ns),
            quality_gate,
            active_issues: Vec::new(),
            session_identity: Arc::new(()),
            pending_selection: None,
            next_selection_id: 0,
        }
    }

    /// Returns the current capture state.
    #[must_use]
    pub const fn state(&self) -> &CaptureState {
        self.session.state()
    }

    /// Returns the configured number of processing attempts already consumed.
    #[must_use]
    pub const fn attempts_used(&self) -> u32 {
        self.session.attempts_used()
    }

    /// Considers one already-computed observation and selects the current frame if quality passes.
    ///
    /// Guidance observations do not consume attempts. A selection is immediately reported in the
    /// returned value, with the session in `Ready`; the caller may send that current frame for
    /// downstream processing and then pass its `SelectionId` to `complete_processing` or
    /// `record_processing_failure`. While that result is pending, later observations do not
    /// change the selected frame or emit another selection. Neither result method authenticates.
    ///
    /// Timeout is checked before the observation, so a frame at the inclusive deadline is never
    /// selected. Timestamps come from one monotonic clock chosen by the caller.
    ///
    /// # Errors
    ///
    /// Returns `InvalidCaptureState` for a regressing timestamp or an already-terminal session.
    pub fn observe(
        &mut self,
        observation: CaptureObservation,
        now_ns: u64,
    ) -> Result<CaptureUpdate, Error> {
        let mut events = self.advance_time_events(now_ns)?;
        if !events.is_empty() {
            return Ok(CaptureUpdate {
                events,
                selection: FrameSelection::None,
            });
        }
        if self.session.state().is_terminal() {
            return Err(Error::new(
                ErrorCode::InvalidCaptureState,
                "sessão de captura já foi encerrada",
            ));
        }
        if self.pending_selection.is_some() {
            return Ok(CaptureUpdate {
                events,
                selection: FrameSelection::None,
            });
        }

        let (issues, select) = match observation {
            CaptureObservation::NoFace => (vec![CaptureIssue::FaceOutOfFrame], false),
            CaptureObservation::MultipleFaces => (vec![CaptureIssue::MultipleFaces], false),
            CaptureObservation::SingleFace(assessment) => {
                if self.quality_gate.is_satisfied(&assessment) {
                    (Vec::new(), true)
                } else if assessment.issues().is_empty() {
                    (vec![CaptureIssue::QualityBelowThreshold], false)
                } else {
                    (assessment.issues().to_vec(), false)
                }
            }
        };
        let selection_id = if select {
            Some(self.next_selection_id()?)
        } else {
            None
        };

        self.replace_issues(issues.clone(), now_ns, &mut events);
        let (next_state, selection) = if let Some(id) = selection_id {
            self.pending_selection = Some(id.clone());
            (
                CaptureState::Ready,
                FrameSelection::SelectedForProcessing(id),
            )
        } else {
            (CaptureState::Guiding(issues), FrameSelection::None)
        };
        self.transition(next_state, now_ns, &mut events);
        Ok(CaptureUpdate { events, selection })
    }

    /// Advances the clock without a frame, emitting timeout state and end events once.
    /// (`REQ-CAP-006`, `REQ-CAP-008`)
    ///
    /// # Errors
    ///
    /// Returns `InvalidCaptureState` if the monotonic timestamp regresses.
    pub fn advance_time(&mut self, now_ns: u64) -> Result<CaptureUpdate, Error> {
        let events = self.advance_time_events(now_ns)?;
        Ok(CaptureUpdate {
            events,
            selection: FrameSelection::None,
        })
    }

    /// Marks downstream processing of the selected frame complete and ends capture.
    ///
    /// This records a completed capture attempt only; it does not authenticate, enroll, or persist.
    /// No caller-supplied approval value is accepted. (`REQ-CAP-006`, `REQ-CAP-007`)
    ///
    /// # Errors
    ///
    /// Returns `InvalidCaptureState` if no frame is ready, the session is terminal, or the clock
    /// regresses. If the deadline elapsed, returns a terminal update with timeout events.
    pub fn complete_processing(
        &mut self,
        selection_id: &SelectionId,
        now_ns: u64,
    ) -> Result<CaptureUpdate, Error> {
        if let Some(update) = self.ensure_active_before_processing(now_ns)? {
            return Ok(update);
        }
        if self.session.state() != &CaptureState::Ready
            || self.pending_selection.as_ref() != Some(selection_id)
        {
            return Err(Error::new(
                ErrorCode::InvalidCaptureState,
                "identificador não corresponde ao frame selecionado pendente",
            ));
        }
        let previous = self.session.state().clone();
        let attempt = self.session.record_attempt(true, Vec::new(), now_ns)?;
        self.pending_selection = None;
        let mut events = vec![attempt];
        self.transition_events(previous, now_ns, &mut events);
        events.push(CaptureEvent::SessionEnded {
            state: self.session.state().clone(),
            timestamp_ns: now_ns,
        });
        Ok(CaptureUpdate {
            events,
            selection: FrameSelection::None,
        })
    }

    /// Records a failed downstream processing attempt without exposing an acceptance switch.
    ///
    /// The selection id binds this failure to its specific frame; a late or repeated response
    /// cannot consume a later selection's attempt. The attempt is consumed only here or by
    /// `complete_processing`, after a frame was selected.
    /// A failed attempt may carry actionable issues from the processing pipeline; passing an empty
    /// list does not create an inferred cause. (`REQ-CAP-006`, `REQ-CAP-007`, `REQ-CAP-009`)
    ///
    /// # Errors
    ///
    /// Returns `InvalidCaptureState` if no frame is ready, the session is terminal, or the clock
    /// regresses. If the deadline elapsed, returns a terminal update with timeout events.
    pub fn record_processing_failure(
        &mut self,
        selection_id: &SelectionId,
        issues: Vec<CaptureIssue>,
        now_ns: u64,
    ) -> Result<CaptureUpdate, Error> {
        if let Some(update) = self.ensure_active_before_processing(now_ns)? {
            return Ok(update);
        }
        if self.session.state() != &CaptureState::Ready
            || self.pending_selection.as_ref() != Some(selection_id)
        {
            return Err(Error::new(
                ErrorCode::InvalidCaptureState,
                "identificador não corresponde ao frame selecionado pendente",
            ));
        }
        let previous = self.session.state().clone();
        let attempt = self.session.record_attempt(false, issues.clone(), now_ns)?;
        self.pending_selection = None;
        let mut events = vec![attempt];
        self.replace_issues(issues, now_ns, &mut events);
        self.transition_events(previous, now_ns, &mut events);
        if self.session.state().is_terminal() {
            events.push(CaptureEvent::SessionEnded {
                state: self.session.state().clone(),
                timestamp_ns: now_ns,
            });
        }
        Ok(CaptureUpdate {
            events,
            selection: FrameSelection::None,
        })
    }

    fn ensure_active_before_processing(
        &mut self,
        now_ns: u64,
    ) -> Result<Option<CaptureUpdate>, Error> {
        let events = self.advance_time_events(now_ns)?;
        if !events.is_empty() {
            return Ok(Some(CaptureUpdate {
                events,
                selection: FrameSelection::None,
            }));
        }
        if self.session.state().is_terminal() {
            return Err(Error::new(
                ErrorCode::InvalidCaptureState,
                "sessão encerrada antes da conclusão do processamento",
            ));
        }
        Ok(None)
    }

    fn advance_time_events(&mut self, now_ns: u64) -> Result<Vec<CaptureEvent>, Error> {
        let previous = self.session.state().clone();
        let event = self.session.advance_time(now_ns)?;
        let Some(event) = event else {
            return Ok(Vec::new());
        };
        self.pending_selection = None;
        let mut events = Vec::with_capacity(2);
        self.transition_events(previous, now_ns, &mut events);
        events.push(event);
        Ok(events)
    }

    fn replace_issues(
        &mut self,
        issues: Vec<CaptureIssue>,
        now_ns: u64,
        events: &mut Vec<CaptureEvent>,
    ) {
        if self.active_issues != issues {
            self.active_issues.clone_from(&issues);
            events.push(CaptureEvent::IssuesUpdated {
                issues,
                timestamp_ns: now_ns,
            });
        }
    }

    fn next_selection_id(&mut self) -> Result<SelectionId, Error> {
        let Some(next) = self.next_selection_id.checked_add(1) else {
            return Err(Error::new(
                ErrorCode::InvalidCaptureState,
                "identificadores de seleção esgotados",
            ));
        };
        let id = SelectionId {
            session_identity: self.session_identity.clone(),
            sequence: self.next_selection_id,
        };
        self.next_selection_id = next;
        Ok(id)
    }

    fn transition(&mut self, next: CaptureState, now_ns: u64, events: &mut Vec<CaptureEvent>) {
        let previous = self.session.state().clone();
        self.session.set_state(next);
        self.transition_events(previous, now_ns, events);
    }

    fn transition_events(
        &self,
        previous: CaptureState,
        now_ns: u64,
        events: &mut Vec<CaptureEvent>,
    ) {
        let next = self.session.state().clone();
        if previous != next {
            events.push(CaptureEvent::StateChanged {
                from: previous,
                to: next,
                timestamp_ns: now_ns,
            });
        }
    }
}
