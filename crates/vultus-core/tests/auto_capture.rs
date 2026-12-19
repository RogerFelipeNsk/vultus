#![allow(missing_docs, clippy::unwrap_used)]

use vultus_core::auto_capture::{
    AutoCaptureSession, CaptureObservation, CaptureUpdate, FrameSelection, SelectionId,
};
use vultus_core::capture::{CaptureConfig, CaptureEvent, CaptureIssue, CaptureState};
use vultus_core::error::ErrorCode;
use vultus_core::signals::{QualityAssessment, QualityGate, Score, SignalOrigin};

fn quality(score: f32, issues: Vec<CaptureIssue>) -> QualityAssessment {
    QualityAssessment::new(Score::new(score).unwrap(), issues, SignalOrigin::Heuristic)
}

fn new_session(max_attempts: u32, timeout_ms: u64) -> AutoCaptureSession {
    AutoCaptureSession::new(
        CaptureConfig::new(max_attempts, timeout_ms).unwrap(),
        QualityGate::new(Score::new(0.8).unwrap()),
        0,
    )
}

fn selected_id(update: &CaptureUpdate) -> Option<SelectionId> {
    match update.selection() {
        FrameSelection::SelectedForProcessing(id) => Some(id.clone()),
        _ => None,
    }
}

#[test]
fn automatic_sequence_guides_then_selects_only_the_frame_at_the_cutoff() {
    let mut session = new_session(3, 10_000);

    let no_face = session.observe(CaptureObservation::NoFace, 1).unwrap();
    assert_eq!(no_face.selection(), &FrameSelection::None);
    assert_eq!(
        no_face.events(),
        &[
            CaptureEvent::IssuesUpdated {
                issues: vec![CaptureIssue::FaceOutOfFrame],
                timestamp_ns: 1,
            },
            CaptureEvent::StateChanged {
                from: CaptureState::Idle,
                to: CaptureState::Guiding(vec![CaptureIssue::FaceOutOfFrame]),
                timestamp_ns: 1,
            },
        ]
    );

    let multiple = session
        .observe(CaptureObservation::MultipleFaces, 2)
        .unwrap();
    assert_eq!(multiple.selection(), &FrameSelection::None);
    assert_eq!(
        multiple.events(),
        &[
            CaptureEvent::IssuesUpdated {
                issues: vec![CaptureIssue::MultipleFaces],
                timestamp_ns: 2,
            },
            CaptureEvent::StateChanged {
                from: CaptureState::Guiding(vec![CaptureIssue::FaceOutOfFrame]),
                to: CaptureState::Guiding(vec![CaptureIssue::MultipleFaces]),
                timestamp_ns: 2,
            },
        ]
    );

    let problem = session
        .observe(
            CaptureObservation::SingleFace(quality(0.95, vec![CaptureIssue::EyesClosed])),
            3,
        )
        .unwrap();
    assert_eq!(problem.selection(), &FrameSelection::None);
    assert!(
        matches!(problem.events().first(), Some(CaptureEvent::IssuesUpdated { issues, .. }) if issues == &[CaptureIssue::EyesClosed])
    );

    let below = session
        .observe(CaptureObservation::SingleFace(quality(0.79, vec![])), 4)
        .unwrap();
    assert_eq!(below.selection(), &FrameSelection::None);
    assert!(below.events().iter().any(|event| matches!(event, CaptureEvent::IssuesUpdated { issues, .. } if issues == &[CaptureIssue::QualityBelowThreshold])));
    assert_eq!(session.attempts_used(), 0, "guidance is not an attempt");

    let at_cutoff = session
        .observe(CaptureObservation::SingleFace(quality(0.8, vec![])), 5)
        .unwrap();
    let selected = selected_id(&at_cutoff).unwrap();
    assert_eq!(
        at_cutoff.events().first(),
        Some(&CaptureEvent::IssuesUpdated {
            issues: vec![],
            timestamp_ns: 5,
        })
    );
    assert_eq!(
        at_cutoff.events().last(),
        Some(&CaptureEvent::StateChanged {
            from: CaptureState::Guiding(vec![CaptureIssue::QualityBelowThreshold]),
            to: CaptureState::Ready,
            timestamp_ns: 5,
        })
    );
    assert_eq!(session.attempts_used(), 0);

    // The pending frame cannot be replaced until its identified result arrives.
    let next = session
        .observe(CaptureObservation::SingleFace(quality(0.8, vec![])), 6)
        .unwrap();
    assert_eq!(next.selection(), &FrameSelection::None);
    assert_eq!(next.events(), []);
    assert_eq!(*session.state(), CaptureState::Ready);
    assert_eq!(session.attempts_used(), 0);
    session.complete_processing(&selected, 7).unwrap();
    assert_eq!(*session.state(), CaptureState::Captured);
}

#[test]
fn pending_selection_ignores_good_bad_absent_and_duplicate_observations_at_same_time() {
    let mut capture = new_session(2, 1_000);
    let selected = capture
        .observe(CaptureObservation::SingleFace(quality(0.8, vec![])), 1)
        .unwrap();
    let id = selected_id(&selected).unwrap();
    for observation in [
        CaptureObservation::SingleFace(quality(0.8, vec![])),
        CaptureObservation::SingleFace(quality(0.1, vec![])),
        CaptureObservation::NoFace,
        CaptureObservation::NoFace,
    ] {
        let update = capture.observe(observation, 1).unwrap();
        assert_eq!(update.selection(), &FrameSelection::None);
        assert_eq!(update.events(), []);
        assert_eq!(*capture.state(), CaptureState::Ready);
        assert_eq!(capture.attempts_used(), 0);
    }
    let pending_state = capture.state().clone();
    assert_eq!(
        capture
            .observe(CaptureObservation::NoFace, 0)
            .unwrap_err()
            .code(),
        ErrorCode::InvalidCaptureState
    );
    assert_eq!(*capture.state(), pending_state);
    assert_eq!(capture.attempts_used(), 0);
    capture.complete_processing(&id, 2).unwrap();
    assert_eq!(*capture.state(), CaptureState::Captured);
}

#[test]
fn all_guidance_categories_are_representable_and_block_even_with_high_score() {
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
    for issue in issues {
        assert_ne!(issue.guidance_code(), "");
        let mut session = new_session(1, 1_000);
        let update = session
            .observe(CaptureObservation::SingleFace(quality(1.0, vec![issue])), 1)
            .unwrap();
        assert_eq!(update.selection(), &FrameSelection::None, "{issue:?}");
        assert!(matches!(session.state(), CaptureState::Guiding(active) if active == &[issue]));
    }
}

#[test]
fn selected_frame_is_only_a_capture_handoff_for_enrollment_or_one_to_one() {
    for intended_flow in ["enrollment", "1:1 verification"] {
        let mut capture = new_session(2, 1_000);
        let update = capture
            .observe(CaptureObservation::SingleFace(quality(0.9, vec![])), 1)
            .unwrap();
        let id = selected_id(&update).unwrap();
        assert_eq!(capture.attempts_used(), 0);
        assert_eq!(*capture.state(), CaptureState::Ready, "{intended_flow}");

        let completed = capture.complete_processing(&id, 2).unwrap();
        assert_eq!(capture.attempts_used(), 1);
        assert_eq!(*capture.state(), CaptureState::Captured);
        assert!(
            completed
                .events()
                .iter()
                .any(|event| matches!(event, CaptureEvent::AttemptRecorded { accepted: true, .. }))
        );
        assert!(completed.events().iter().any(|event| matches!(
            event,
            CaptureEvent::SessionEnded {
                state: CaptureState::Captured,
                ..
            }
        )));
    }
}

#[test]
fn failed_processing_consumes_only_selected_attempts_and_exhausts_at_the_limit() {
    let mut session = new_session(2, 1_000);
    for now in [1, 3] {
        let selected = session
            .observe(CaptureObservation::SingleFace(quality(0.9, vec![])), now)
            .unwrap();
        let id = selected_id(&selected).unwrap();
        let failure = session
            .record_processing_failure(&id, vec![], now + 1)
            .unwrap();
        assert!(failure.events().iter().any(|event| matches!(
            event,
            CaptureEvent::AttemptRecorded {
                accepted: false,
                ..
            }
        )));
        assert_eq!(session.attempts_used(), if now == 1 { 1 } else { 2 });
    }
    assert_eq!(*session.state(), CaptureState::AttemptsExhausted);
    assert_eq!(session.advance_time(4).unwrap().events(), []);
}

#[test]
fn stale_repeated_and_post_terminal_results_cannot_consume_a_later_selection() {
    let mut capture = new_session(3, 1_000);
    let first = capture
        .observe(CaptureObservation::SingleFace(quality(0.9, vec![])), 1)
        .unwrap();
    let first_id = selected_id(&first).unwrap();
    capture
        .record_processing_failure(&first_id, vec![], 2)
        .unwrap();
    assert_eq!(capture.attempts_used(), 1);

    let second = capture
        .observe(CaptureObservation::SingleFace(quality(0.9, vec![])), 3)
        .unwrap();
    let second_id = selected_id(&second).unwrap();
    assert_ne!(first_id, second_id);

    assert_eq!(
        capture
            .complete_processing(&first_id, 4)
            .unwrap_err()
            .code(),
        ErrorCode::InvalidCaptureState
    );
    assert_eq!(
        capture
            .record_processing_failure(&first_id, vec![], 5)
            .unwrap_err()
            .code(),
        ErrorCode::InvalidCaptureState
    );
    assert_eq!(
        capture
            .complete_processing(&first_id, 6)
            .unwrap_err()
            .code(),
        ErrorCode::InvalidCaptureState,
        "a repeated stale response remains invalid"
    );
    assert_eq!(capture.attempts_used(), 1);
    assert_eq!(*capture.state(), CaptureState::Ready);

    capture.complete_processing(&second_id, 7).unwrap();
    assert_eq!(capture.attempts_used(), 2);
    assert_eq!(*capture.state(), CaptureState::Captured);
    assert_eq!(
        capture
            .complete_processing(&second_id, 8)
            .unwrap_err()
            .code(),
        ErrorCode::InvalidCaptureState
    );
    assert_eq!(
        capture
            .record_processing_failure(&second_id, vec![], 9)
            .unwrap_err()
            .code(),
        ErrorCode::InvalidCaptureState
    );
    assert_eq!(capture.attempts_used(), 2);
    assert_eq!(capture.advance_time(9).unwrap().events(), []);

    let mut other_session = new_session(2, 1_000);
    let other = other_session
        .observe(CaptureObservation::SingleFace(quality(0.9, vec![])), 1)
        .unwrap();
    let other_id = selected_id(&other).unwrap();
    assert_eq!(
        other_session
            .complete_processing(&first_id, 2)
            .unwrap_err()
            .code(),
        ErrorCode::InvalidCaptureState,
        "a token from another session is invalid even when its sequence matches"
    );
    assert_eq!(other_session.attempts_used(), 0);
    assert_eq!(*other_session.state(), CaptureState::Ready);
    other_session.complete_processing(&other_id, 2).unwrap();
}

#[test]
fn timeout_is_inclusive_precedes_a_good_frame_and_emits_once() {
    let mut with_frame = new_session(2, 1);
    let deadline = with_frame
        .observe(
            CaptureObservation::SingleFace(quality(1.0, vec![])),
            1_000_000,
        )
        .unwrap();
    assert_eq!(deadline.selection(), &FrameSelection::None);
    assert_eq!(
        deadline.events().first(),
        Some(&CaptureEvent::StateChanged {
            from: CaptureState::Idle,
            to: CaptureState::TimedOut,
            timestamp_ns: 1_000_000,
        })
    );
    assert_eq!(
        deadline.events().last(),
        Some(&CaptureEvent::SessionEnded {
            state: CaptureState::TimedOut,
            timestamp_ns: 1_000_000,
        })
    );
    assert_eq!(
        deadline
            .events()
            .iter()
            .filter(|event| matches!(event, CaptureEvent::SessionEnded { .. }))
            .count(),
        1
    );
    assert_eq!(with_frame.advance_time(1_000_000).unwrap().events(), []);

    let mut without_frame = new_session(2, 1);
    let timeout = without_frame.advance_time(1_000_000).unwrap();
    assert_eq!(timeout.selection(), &FrameSelection::None);
    assert_eq!(
        timeout.events().last(),
        Some(&CaptureEvent::SessionEnded {
            state: CaptureState::TimedOut,
            timestamp_ns: 1_000_000,
        })
    );
}

#[test]
fn exact_deadline_while_processing_times_out_through_success_and_failure_routes() {
    let deadline_ns = 1_000_000;
    for finish_as_failure in [false, true] {
        let mut capture = new_session(2, 1);
        let selected = capture
            .observe(
                CaptureObservation::SingleFace(quality(0.9, vec![])),
                deadline_ns - 1,
            )
            .unwrap();
        let id = selected_id(&selected).unwrap();

        let timed_out = if finish_as_failure {
            capture
                .record_processing_failure(&id, vec![], deadline_ns)
                .unwrap()
        } else {
            capture.complete_processing(&id, deadline_ns).unwrap()
        };
        assert_eq!(timed_out.selection(), &FrameSelection::None);
        assert_eq!(*capture.state(), CaptureState::TimedOut);
        assert_eq!(capture.attempts_used(), 0);
        assert_eq!(
            timed_out
                .events()
                .iter()
                .filter(|event| matches!(
                    event,
                    CaptureEvent::SessionEnded {
                        state: CaptureState::TimedOut,
                        ..
                    }
                ))
                .count(),
            1
        );
        assert_eq!(capture.advance_time(deadline_ns).unwrap().events(), []);
        for repeated_as_failure in [false, true] {
            let repeated = if repeated_as_failure {
                capture.record_processing_failure(&id, vec![], deadline_ns + 1)
            } else {
                capture.complete_processing(&id, deadline_ns + 1)
            };
            assert_eq!(
                repeated.unwrap_err().code(),
                ErrorCode::InvalidCaptureState,
                "a response after timeout must not reopen or re-end the session"
            );
        }
        assert_eq!(*capture.state(), CaptureState::TimedOut);
        assert_eq!(capture.attempts_used(), 0);
    }
}

#[test]
fn late_responses_after_timeout_do_not_consume_or_end_twice() {
    let deadline_ns = 1_000_000;
    let mut capture = new_session(3, 1);
    let first = capture
        .observe(CaptureObservation::SingleFace(quality(0.9, vec![])), 1)
        .unwrap();
    let first_id = selected_id(&first).unwrap();
    capture
        .record_processing_failure(&first_id, vec![], 2)
        .unwrap();
    let second = capture
        .observe(CaptureObservation::SingleFace(quality(0.9, vec![])), 3)
        .unwrap();
    let second_id = selected_id(&second).unwrap();

    let ended = capture.advance_time(deadline_ns).unwrap();
    assert_eq!(
        ended.events(),
        &[
            CaptureEvent::StateChanged {
                from: CaptureState::Ready,
                to: CaptureState::TimedOut,
                timestamp_ns: deadline_ns,
            },
            CaptureEvent::SessionEnded {
                state: CaptureState::TimedOut,
                timestamp_ns: deadline_ns,
            },
        ]
    );
    for id in [&first_id, &second_id] {
        assert_eq!(
            capture
                .complete_processing(id, deadline_ns)
                .unwrap_err()
                .code(),
            ErrorCode::InvalidCaptureState
        );
        assert_eq!(
            capture
                .record_processing_failure(id, vec![], deadline_ns + 1)
                .unwrap_err()
                .code(),
            ErrorCode::InvalidCaptureState
        );
    }
    assert_eq!(
        capture
            .observe(
                CaptureObservation::SingleFace(quality(1.0, vec![])),
                deadline_ns + 2
            )
            .unwrap_err()
            .code(),
        ErrorCode::InvalidCaptureState
    );
    assert_eq!(*capture.state(), CaptureState::TimedOut);
    assert_eq!(capture.attempts_used(), 1);
    assert_eq!(capture.advance_time(deadline_ns + 3).unwrap().events(), []);
}

#[test]
fn pending_selection_still_times_out_at_the_exact_deadline_on_observe() {
    let deadline_ns = 1_000_000;
    let mut capture = new_session(2, 1);
    let selected = capture
        .observe(CaptureObservation::SingleFace(quality(0.9, vec![])), 1)
        .unwrap();
    let id = selected_id(&selected).unwrap();
    let ignored = capture
        .observe(CaptureObservation::NoFace, deadline_ns - 1)
        .unwrap();
    assert_eq!(ignored.events(), []);
    assert_eq!(*capture.state(), CaptureState::Ready);

    let timed_out = capture
        .observe(
            CaptureObservation::SingleFace(quality(1.0, vec![])),
            deadline_ns,
        )
        .unwrap();
    assert_eq!(timed_out.selection(), &FrameSelection::None);
    assert_eq!(
        timed_out.events().last(),
        Some(&CaptureEvent::SessionEnded {
            state: CaptureState::TimedOut,
            timestamp_ns: deadline_ns,
        })
    );
    assert_eq!(
        capture
            .complete_processing(&id, deadline_ns)
            .unwrap_err()
            .code(),
        ErrorCode::InvalidCaptureState
    );
    assert_eq!(capture.attempts_used(), 0);
}

#[test]
fn last_attempt_exhaustion_and_clock_regression_are_deterministic() {
    let mut session = new_session(1, 10);
    let error = session
        .advance_time(1)
        .expect("advancing before the deadline is valid");
    assert_eq!(error.events(), []);
    let state_before_regression = session.state().clone();
    assert_eq!(
        session
            .observe(CaptureObservation::NoFace, 0)
            .unwrap_err()
            .code(),
        ErrorCode::InvalidCaptureState
    );
    assert_eq!(*session.state(), state_before_regression);
    assert_eq!(session.attempts_used(), 0);

    let selected = session
        .observe(CaptureObservation::SingleFace(quality(0.8, vec![])), 2)
        .unwrap();
    let id = selected_id(&selected).unwrap();
    let final_attempt = session
        .record_processing_failure(&id, vec![CaptureIssue::InsufficientLighting], 2)
        .unwrap();
    assert!(final_attempt.events().iter().any(|event| matches!(
        event,
        CaptureEvent::AttemptRecorded {
            attempt: 1,
            max_attempts: 1,
            accepted: false,
            ..
        }
    )));
    assert_eq!(
        final_attempt.events().last(),
        Some(&CaptureEvent::SessionEnded {
            state: CaptureState::AttemptsExhausted,
            timestamp_ns: 2,
        })
    );
}

#[test]
fn transitions_replace_stale_feedback_and_low_quality_has_an_actionable_reason() {
    let mut session = new_session(2, 1_000);
    session.observe(CaptureObservation::NoFace, 1).unwrap();
    let low = session
        .observe(CaptureObservation::SingleFace(quality(0.1, vec![])), 2)
        .unwrap();
    assert!(low.events().iter().any(|event| matches!(
        event,
        CaptureEvent::IssuesUpdated { issues, .. }
            if issues == &[CaptureIssue::QualityBelowThreshold]
    )));
    let absent = session.observe(CaptureObservation::NoFace, 3).unwrap();
    assert_eq!(
        absent.events(),
        &[
            CaptureEvent::IssuesUpdated {
                issues: vec![CaptureIssue::FaceOutOfFrame],
                timestamp_ns: 3,
            },
            CaptureEvent::StateChanged {
                from: CaptureState::Guiding(vec![CaptureIssue::QualityBelowThreshold]),
                to: CaptureState::Guiding(vec![CaptureIssue::FaceOutOfFrame]),
                timestamp_ns: 3,
            },
        ],
        "absence replaces the low-quality reason instead of accumulating it"
    );
    assert_eq!(
        *session.state(),
        CaptureState::Guiding(vec![CaptureIssue::FaceOutOfFrame])
    );
    let ready = session
        .observe(CaptureObservation::SingleFace(quality(0.8, vec![])), 4)
        .unwrap();
    assert!(ready.events().iter().any(
        |event| matches!(event, CaptureEvent::IssuesUpdated { issues, .. } if issues.is_empty())
    ));
    assert!(matches!(
        ready.selection(),
        FrameSelection::SelectedForProcessing(_)
    ));
}
