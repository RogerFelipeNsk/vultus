#![allow(missing_docs, clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::sync::{Arc, Barrier, Mutex, MutexGuard};
use std::thread;

use vultus_core::error::ErrorCode;
use vultus_ffi::auto_capture_bridge::{
    self as bridge, ENCODING_VERSION, EVENT_ATTEMPT_RECORDED, EVENT_ISSUES_UPDATED,
    EVENT_SESSION_ENDED, EVENT_STATE_CHANGED, MAX_ISSUES_PER_CALL, MAX_LIVE_SESSIONS,
    MAX_TOKENS_PER_SESSION, OBSERVATION_MULTIPLE_FACES, OBSERVATION_NO_FACE,
    OBSERVATION_SINGLE_FACE, state_code,
};

// The registries are process-wide; serialize tests so live counts stay exact.
static SERIAL: Mutex<()> = Mutex::new(());

fn serial() -> MutexGuard<'static, ()> {
    SERIAL
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

const FACE_OUT_OF_FRAME: i32 = 0;
const MULTIPLE_FACES: i32 = 4;
const QUALITY_BELOW_THRESHOLD: i32 = 8;

#[derive(Debug, PartialEq, Eq, Clone)]
struct State {
    code: i64,
    aux: i64,
    issues: Vec<i64>,
}

#[derive(Debug, PartialEq, Eq, Clone)]
enum Event {
    Changed(i64, State, State),
    Issues(i64, Vec<i64>),
    Attempt(i64, i64, i64, bool),
    Ended(i64, State),
}

struct Reader<'a> {
    data: &'a [i64],
    pos: usize,
}

impl Reader<'_> {
    fn next(&mut self) -> i64 {
        let value = self.data[self.pos];
        self.pos += 1;
        value
    }
    fn state(&mut self) -> State {
        let code = self.next();
        let aux = self.next();
        let issues = self.issues();
        State { code, aux, issues }
    }
    fn issues(&mut self) -> Vec<i64> {
        let n = usize::try_from(self.next()).unwrap();
        (0..n).map(|_| self.next()).collect()
    }
}

fn decode(data: &[i64]) -> (i64, Vec<Event>) {
    let mut r = Reader { data, pos: 0 };
    assert_eq!(r.next(), ENCODING_VERSION);
    let token = r.next();
    let count = r.next();
    let mut events = Vec::new();
    for _ in 0..count {
        let kind = r.next();
        let ts = r.next();
        events.push(match kind {
            EVENT_STATE_CHANGED => {
                let from = r.state();
                let to = r.state();
                Event::Changed(ts, from, to)
            }
            EVENT_ISSUES_UPDATED => Event::Issues(ts, r.issues()),
            EVENT_ATTEMPT_RECORDED => {
                let attempt = r.next();
                let max = r.next();
                let accepted = r.next() == 1;
                Event::Attempt(ts, attempt, max, accepted)
            }
            EVENT_SESSION_ENDED => Event::Ended(ts, r.state()),
            other => panic!("unknown kind {other}"),
        });
    }
    assert_eq!(r.pos, data.len(), "no trailing data");
    (token, events)
}

fn st(code: i64, issues: &[i64]) -> State {
    State {
        code,
        aux: 0,
        issues: issues.to_vec(),
    }
}

fn snapshot(handle: i64) -> (State, i64, i64) {
    let data = bridge::state(handle).unwrap();
    let mut r = Reader {
        data: &data,
        pos: 0,
    };
    assert_eq!(r.next(), ENCODING_VERSION);
    let state = r.state();
    let used = r.next();
    let max = r.next();
    assert_eq!(r.pos, data.len());
    (state, used, max)
}

fn good(handle: i64, now: i64) -> i64 {
    decode(&bridge::observe(handle, OBSERVATION_SINGLE_FACE, 0.8, &[], now).unwrap()).0
}

fn code_of<T: std::fmt::Debug>(result: Result<T, vultus_ffi::error::FfiError>) -> ErrorCode {
    result.unwrap_err().code()
}

#[test]
fn sequence_selects_once_at_the_cutoff_and_encodes_ordered_events() {
    let _s = serial();
    let h = bridge::create(3, 10_000, 0.8, 0).unwrap();

    let (token, events) = decode(&bridge::observe(h, OBSERVATION_NO_FACE, 0.0, &[], 1).unwrap());
    assert_eq!(token, 0);
    assert_eq!(
        events,
        vec![
            Event::Issues(1, vec![0]),
            Event::Changed(1, st(state_code::IDLE, &[]), st(state_code::GUIDING, &[0])),
        ]
    );

    let (token, events) =
        decode(&bridge::observe(h, OBSERVATION_MULTIPLE_FACES, 0.0, &[], 2).unwrap());
    assert_eq!(token, 0);
    assert_eq!(events[0], Event::Issues(2, vec![i64::from(MULTIPLE_FACES)]));

    // Misaligned single face: caller-provided framing issue blocks even a high score.
    let (token, _) = decode(
        &bridge::observe(h, OBSERVATION_SINGLE_FACE, 0.99, &[FACE_OUT_OF_FRAME], 3).unwrap(),
    );
    assert_eq!(token, 0);

    let (token, events) =
        decode(&bridge::observe(h, OBSERVATION_SINGLE_FACE, 0.799_999, &[], 4).unwrap());
    assert_eq!(token, 0);
    assert_eq!(events[0], Event::Issues(4, vec![8]));

    let (token, events) =
        decode(&bridge::observe(h, OBSERVATION_SINGLE_FACE, 0.8, &[], 5).unwrap());
    assert!(token > 0, "score equal to the cut-off selects");
    assert_eq!(
        events,
        vec![
            Event::Issues(5, vec![]),
            Event::Changed(5, st(state_code::GUIDING, &[8]), st(state_code::READY, &[])),
        ]
    );

    for now in [5, 6, 7] {
        let (repeat, events) =
            decode(&bridge::observe(h, OBSERVATION_SINGLE_FACE, 1.0, &[], now).unwrap());
        assert_eq!(repeat, 0, "repeated frames never select again");
        assert_eq!(events, Vec::<Event>::new());
    }
    assert_eq!(snapshot(h), (st(state_code::READY, &[]), 0, 3));

    let (_, events) = decode(&bridge::complete_processing(h, token, 8).unwrap());
    assert_eq!(
        events,
        vec![
            Event::Attempt(8, 1, 3, true),
            Event::Changed(8, st(state_code::READY, &[]), st(state_code::CAPTURED, &[])),
            Event::Ended(8, st(state_code::CAPTURED, &[])),
        ]
    );
    assert_eq!(
        code_of(bridge::complete_processing(h, token, 9)),
        ErrorCode::InvalidCaptureState
    );
    bridge::close(h);
}

#[test]
fn stale_foreign_repeated_and_closed_tokens_never_consume_the_current_selection() {
    let _s = serial();
    let a = bridge::create(3, 10_000, 0.8, 0).unwrap();
    let b = bridge::create(3, 10_000, 0.8, 0).unwrap();

    let first = good(a, 1);
    bridge::record_processing_failure(a, first, &[], 2).unwrap();
    let second = good(a, 3);
    assert_ne!(first, second);

    for result in [
        bridge::complete_processing(a, first, 4),
        bridge::record_processing_failure(a, first, &[], 5),
        bridge::complete_processing(a, first, 6),
    ] {
        assert_eq!(code_of(result), ErrorCode::InvalidCaptureState);
    }
    assert_eq!(snapshot(a), (st(state_code::READY, &[]), 1, 3));

    // A live token from another session is resolved and rejected by the core itself.
    let foreign = good(b, 1);
    assert_eq!(
        code_of(bridge::complete_processing(a, foreign, 7)),
        ErrorCode::InvalidCaptureState
    );
    assert_eq!(
        code_of(bridge::complete_processing(b, second, 2)),
        ErrorCode::InvalidCaptureState
    );
    assert_eq!(snapshot(a).1, 1);
    assert_eq!(snapshot(b), (st(state_code::READY, &[]), 0, 3));

    bridge::complete_processing(a, second, 8).unwrap();
    assert_eq!(snapshot(a), (st(state_code::CAPTURED, &[]), 2, 3));

    bridge::close(b);
    assert_eq!(
        code_of(bridge::complete_processing(b, foreign, 3)),
        ErrorCode::InvalidCaptureState,
        "token of a closed session is unknown"
    );
    for bad in [0, -1, i64::MAX] {
        assert_eq!(
            code_of(bridge::complete_processing(a, bad, 9)),
            ErrorCode::InvalidCaptureState
        );
    }
    bridge::close(a);
}

#[test]
fn failure_exhaustion_and_exact_timeout_with_and_without_frames() {
    let _s = serial();
    let h = bridge::create(2, 1, 0.5, 0).unwrap();
    let t1 = good(h, 1);
    bridge::record_processing_failure(h, t1, &[], 2).unwrap();
    let t2 = good(h, 3);
    let (_, events) =
        decode(&bridge::record_processing_failure(h, t2, &[QUALITY_BELOW_THRESHOLD], 4).unwrap());
    assert_eq!(
        events.last(),
        Some(&Event::Ended(4, st(state_code::ATTEMPTS_EXHAUSTED, &[])))
    );
    assert_eq!(snapshot(h).1, 2);
    bridge::close(h);

    let deadline = 1_000_000;
    // Without frames: the clock alone ends the session, once.
    let idle = bridge::create(2, 1, 0.5, 0).unwrap();
    assert_eq!(
        decode(&bridge::advance_time(idle, deadline - 1).unwrap()).1,
        Vec::<Event>::new()
    );
    let (_, events) = decode(&bridge::advance_time(idle, deadline).unwrap());
    assert_eq!(
        events,
        vec![
            Event::Changed(
                deadline,
                st(state_code::IDLE, &[]),
                st(state_code::TIMED_OUT, &[])
            ),
            Event::Ended(deadline, st(state_code::TIMED_OUT, &[])),
        ]
    );
    assert_eq!(
        decode(&bridge::advance_time(idle, deadline + 5).unwrap()).1,
        Vec::<Event>::new()
    );
    bridge::close(idle);

    // With a good frame exactly at the deadline: timeout wins, no selection.
    let framed = bridge::create(2, 1, 0.5, 0).unwrap();
    let (token, events) =
        decode(&bridge::observe(framed, OBSERVATION_SINGLE_FACE, 1.0, &[], deadline).unwrap());
    assert_eq!(token, 0);
    assert_eq!(
        events
            .iter()
            .filter(|e| matches!(e, Event::Ended(..)))
            .count(),
        1
    );
    bridge::close(framed);

    // During processing: the pending token becomes invalid after the timeout.
    let pending = bridge::create(2, 1, 0.5, 0).unwrap();
    let token = good(pending, 10);
    let (_, events) = decode(&bridge::complete_processing(pending, token, deadline).unwrap());
    assert_eq!(
        events.last(),
        Some(&Event::Ended(deadline, st(state_code::TIMED_OUT, &[])))
    );
    assert_eq!(
        code_of(bridge::complete_processing(pending, token, deadline + 1)),
        ErrorCode::InvalidCaptureState
    );
    assert_eq!(
        code_of(bridge::record_processing_failure(
            pending,
            token,
            &[],
            deadline + 2
        )),
        ErrorCode::InvalidCaptureState
    );
    assert_eq!(snapshot(pending), (st(state_code::TIMED_OUT, &[]), 0, 2));
    bridge::close(pending);
}

#[test]
fn feedback_is_replaced_when_low_quality_turns_into_absence() {
    let _s = serial();
    let h = bridge::create(2, 10_000, 0.8, 0).unwrap();
    bridge::observe(h, OBSERVATION_SINGLE_FACE, 0.1, &[], 1).unwrap();
    let (_, events) = decode(&bridge::observe(h, OBSERVATION_NO_FACE, 0.0, &[], 2).unwrap());
    assert_eq!(
        events,
        vec![
            Event::Issues(2, vec![0]),
            Event::Changed(
                2,
                st(state_code::GUIDING, &[8]),
                st(state_code::GUIDING, &[0])
            ),
        ]
    );
    let (_, events) = decode(&bridge::observe(h, OBSERVATION_NO_FACE, 0.0, &[], 3).unwrap());
    assert_eq!(
        events,
        Vec::<Event>::new(),
        "identical feedback is not repeated"
    );
    bridge::close(h);
}

#[test]
fn invalid_values_handles_and_clock_are_rejected_without_mutation() {
    let _s = serial();
    for (attempts, timeout, score, start) in [
        (0, 1, 0.5, 0),
        (-1, 1, 0.5, 0),
        (1, 0, 0.5, 0),
        (1, -5, 0.5, 0),
        (1, 1, f32::NAN, 0),
        (1, 1, 1.01, 0),
        (1, 1, 0.5, -1),
    ] {
        assert!(bridge::create(attempts, timeout, score, start).is_err());
    }
    let h = bridge::create(2, 10_000, 0.8, 100).unwrap();
    let before = snapshot(h);
    for (kind, score, issues) in [
        (9, 0.5_f32, vec![]),
        (OBSERVATION_SINGLE_FACE, f32::NAN, vec![]),
        (OBSERVATION_SINGLE_FACE, -0.1, vec![]),
        (OBSERVATION_SINGLE_FACE, 0.9, vec![9]),
        (OBSERVATION_SINGLE_FACE, 0.9, vec![-1]),
        (
            OBSERVATION_SINGLE_FACE,
            0.9,
            vec![0; MAX_ISSUES_PER_CALL + 1],
        ),
    ] {
        assert_eq!(
            code_of(bridge::observe(h, kind, score, &issues, 200)),
            ErrorCode::InvalidSignalValue
        );
    }
    assert_eq!(
        code_of(bridge::observe(h, OBSERVATION_NO_FACE, 0.0, &[], 99)),
        ErrorCode::InvalidCaptureState,
        "clock regression before start"
    );
    assert_eq!(
        code_of(bridge::advance_time(h, -1)),
        ErrorCode::InvalidCaptureState
    );
    assert_eq!(snapshot(h), before);

    bridge::close(h);
    bridge::close(h);
    for handle in [h, 0, -7, i64::MAX] {
        assert_eq!(
            code_of(bridge::observe(handle, OBSERVATION_NO_FACE, 0.0, &[], 300)),
            ErrorCode::InvalidCaptureState
        );
        assert_eq!(
            code_of(bridge::advance_time(handle, 300)),
            ErrorCode::InvalidCaptureState
        );
        assert_eq!(
            code_of(bridge::state(handle)),
            ErrorCode::InvalidCaptureState
        );
        bridge::close(handle);
    }
}

#[test]
fn registries_do_not_grow_after_sessions_close_and_tokens_are_bounded() {
    let _s = serial();
    let base_sessions = bridge::live_session_count();
    let base_tokens = bridge::live_token_count();
    for _ in 0..200 {
        let h = bridge::create(3, 10_000, 0.5, 0).unwrap();
        let token = good(h, 1);
        bridge::complete_processing(h, token, 2).unwrap();
        bridge::close(h);
    }
    assert_eq!(bridge::live_session_count(), base_sessions);
    assert_eq!(bridge::live_token_count(), base_tokens);

    let many = bridge::create(1_000, 10_000, 0.5, 0).unwrap();
    let mut now = 1;
    let mut first = 0;
    for i in 0..(MAX_TOKENS_PER_SESSION + 5) {
        let token = good(many, now);
        if i == 0 {
            first = token;
        }
        bridge::record_processing_failure(many, token, &[], now + 1).unwrap();
        now += 2;
    }
    assert_eq!(
        bridge::live_token_count(),
        base_tokens + MAX_TOKENS_PER_SESSION
    );
    assert_eq!(
        code_of(bridge::complete_processing(many, first, now)),
        ErrorCode::InvalidCaptureState,
        "evicted token is unknown"
    );
    bridge::close(many);
    assert_eq!(bridge::live_token_count(), base_tokens);

    let opened: Vec<i64> = (0..MAX_LIVE_SESSIONS - base_sessions)
        .map(|_| bridge::create(1, 1, 0.5, 0).unwrap())
        .collect();
    assert_eq!(
        code_of(bridge::create(1, 1, 0.5, 0)),
        ErrorCode::InvalidCaptureState
    );
    for h in opened {
        bridge::close(h);
    }
    assert_eq!(bridge::live_session_count(), base_sessions);
}

#[test]
fn concurrent_close_never_panics_deadlocks_or_leaks_tokens() {
    let _s = serial();
    let base_tokens = bridge::live_token_count();
    for _ in 0..50 {
        let h = bridge::create(1_000, 10_000, 0.5, 0).unwrap();
        let barrier = Arc::new(Barrier::new(3));
        let workers: Vec<_> = (0..2)
            .map(|worker| {
                let barrier = Arc::clone(&barrier);
                thread::spawn(move || {
                    barrier.wait();
                    for step in 0..200_i64 {
                        let now = 1 + step * 2 + worker;
                        match bridge::observe(h, OBSERVATION_SINGLE_FACE, 0.9, &[], now) {
                            Ok(encoded) => {
                                let token = decode(&encoded).0;
                                if token > 0 {
                                    let _ = bridge::record_processing_failure(h, token, &[], now);
                                }
                            }
                            Err(err) => {
                                assert_eq!(err.code(), ErrorCode::InvalidCaptureState);
                            }
                        }
                    }
                })
            })
            .collect();
        barrier.wait();
        bridge::close(h);
        for worker in workers {
            worker.join().expect("worker must not panic");
        }
        assert_eq!(code_of(bridge::state(h)), ErrorCode::InvalidCaptureState);
        assert_eq!(
            bridge::live_token_count(),
            base_tokens,
            "no token survives close"
        );
    }
}
