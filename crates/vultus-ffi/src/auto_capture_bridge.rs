//! Handle-based bridge from platform bindings to the T15 [`AutoCaptureSession`]
//! (`REQ-CAP-001`, `REQ-CAP-004`, `REQ-CAP-006`, `REQ-CAP-007`, `REQ-CAP-008`, `REQ-CAP-009`).
//!
//! The bridge keeps no capture state of its own: every transition, attempt count, deadline and
//! selection check is delegated to [`AutoCaptureSession`]. It only maps opaque `i64` handles and
//! selection tokens (process-wide counters, never pointers) to Rust values, validates primitive
//! inputs, and encodes [`CaptureUpdate`] events into a flat, versioned `i64` array.
//!
//! No image, score, bounding box or other biometric value is retained or emitted.
//!
//! # Lock order
//!
//! `SESSIONS` is never held while another lock is taken. When both are needed, an entry lock is
//! taken before `TOKENS`. `close` follows the same order, so concurrent calls cannot deadlock.
//!
//! # Encoded update layout (`ENCODING_VERSION = 1`)
//!
//! `[version, selection_token (0 = none), event_count, event…]`, each event being
//! `[kind, timestamp_ns, payload…]`:
//! - `EVENT_STATE_CHANGED`: `state(from)`, `state(to)`
//! - `EVENT_ISSUES_UPDATED`: `n`, `issue…`
//! - `EVENT_ATTEMPT_RECORDED`: `attempt`, `max_attempts`, `accepted (0|1)`
//! - `EVENT_SESSION_ENDED`: `state`
//!
//! A `state` is `[state_code, aux, n, issue…]`; `aux` is the numeric error for `Failed`, else `0`.
//! The state snapshot is `[version, state…, attempts_used, max_attempts]`.

use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};

use vultus_core::auto_capture::{
    AutoCaptureSession, CaptureObservation, CaptureUpdate, FrameSelection, SelectionId,
};
use vultus_core::capture::{CaptureConfig, CaptureEvent, CaptureIssue, CaptureState};
use vultus_core::error::ErrorCode;
use vultus_core::signals::{QualityAssessment, QualityGate, Score, SignalOrigin};

use crate::error::FfiError;

/// Version of the flat `i64` encoding returned by this bridge.
pub const ENCODING_VERSION: i64 = 1;
/// Event kind: state transition.
pub const EVENT_STATE_CHANGED: i64 = 1;
/// Event kind: full replacement of the active guidance issues.
pub const EVENT_ISSUES_UPDATED: i64 = 2;
/// Event kind: processing attempt recorded.
pub const EVENT_ATTEMPT_RECORDED: i64 = 3;
/// Event kind: terminal session end (emitted once).
pub const EVENT_SESSION_ENDED: i64 = 4;

/// Observation kind: no face in the frame.
pub const OBSERVATION_NO_FACE: i32 = 0;
/// Observation kind: more than one face in the frame.
pub const OBSERVATION_MULTIPLE_FACES: i32 = 1;
/// Observation kind: one face with a caller-computed assessment.
pub const OBSERVATION_SINGLE_FACE: i32 = 2;

/// Maximum issues accepted per call (the core defines nine distinct issues).
pub const MAX_ISSUES_PER_CALL: usize = 16;
/// Maximum simultaneously open sessions per process.
pub const MAX_LIVE_SESSIONS: usize = 64;
/// Selection tokens kept per session for stale-response checks; older tokens become unknown.
pub const MAX_TOKENS_PER_SESSION: usize = 16;

const ISSUES: [CaptureIssue; 9] = [
    CaptureIssue::FaceOutOfFrame,
    CaptureIssue::InadequateDistance,
    CaptureIssue::InsufficientLighting,
    CaptureIssue::ExcessiveMotion,
    CaptureIssue::MultipleFaces,
    CaptureIssue::EyesClosed,
    CaptureIssue::InadequateAngle,
    CaptureIssue::GlareOrOcclusion,
    CaptureIssue::QualityBelowThreshold,
];

struct Entry {
    session: AutoCaptureSession,
    max_attempts: u32,
    closed: bool,
    tokens: VecDeque<i64>,
}

static SESSIONS: OnceLock<Mutex<HashMap<i64, Arc<Mutex<Entry>>>>> = OnceLock::new();
static TOKENS: OnceLock<Mutex<HashMap<i64, (i64, SelectionId)>>> = OnceLock::new();
static NEXT_HANDLE: AtomicI64 = AtomicI64::new(1);
static NEXT_TOKEN: AtomicI64 = AtomicI64::new(1);

fn sessions() -> &'static Mutex<HashMap<i64, Arc<Mutex<Entry>>>> {
    SESSIONS.get_or_init(|| Mutex::new(HashMap::new()))
}

fn tokens() -> &'static Mutex<HashMap<i64, (i64, SelectionId)>> {
    TOKENS.get_or_init(|| Mutex::new(HashMap::new()))
}

fn lock<T>(mutex: &Mutex<T>) -> Result<MutexGuard<'_, T>, FfiError> {
    mutex.lock().map_err(|_| {
        FfiError::new(
            ErrorCode::InvalidCaptureState,
            "falha de bloqueio na sessão de captura automática",
        )
    })
}

fn invalid_state(message: &str) -> FfiError {
    FfiError::new(ErrorCode::InvalidCaptureState, message)
}

fn invalid_signal(message: String) -> FfiError {
    FfiError::new(ErrorCode::InvalidSignalValue, message)
}

fn timestamp(now_ns: i64) -> Result<u64, FfiError> {
    u64::try_from(now_ns).map_err(|_| invalid_state("timestamp monotônico negativo"))
}

fn next_id(counter: &AtomicI64) -> Result<i64, FfiError> {
    let id = counter.fetch_add(1, Ordering::Relaxed);
    if id <= 0 {
        return Err(invalid_state("identificadores esgotados"));
    }
    Ok(id)
}

/// Returns the number of open sessions (diagnostic for leak tests).
#[doc(hidden)]
#[must_use]
pub fn live_session_count() -> usize {
    sessions().lock().map_or(0, |guard| guard.len())
}

/// Returns the number of retained selection tokens (diagnostic for leak tests).
#[doc(hidden)]
#[must_use]
pub fn live_token_count() -> usize {
    tokens().lock().map_or(0, |guard| guard.len())
}

/// Opens a session and returns its positive opaque handle.
///
/// # Errors
///
/// Returns `InvalidCaptureState` for invalid limits, negative start time or too many open
/// sessions, and `InvalidSignalValue` for an invalid quality cut-off.
pub fn create(
    max_attempts: i32,
    session_timeout_ms: i64,
    min_quality_score: f32,
    started_at_ns: i64,
) -> Result<i64, FfiError> {
    let max_attempts =
        u32::try_from(max_attempts).map_err(|_| invalid_state("max_attempts deve ser >= 1"))?;
    let timeout_ms = u64::try_from(session_timeout_ms)
        .map_err(|_| invalid_state("session_timeout_ms deve ser >= 1"))?;
    let config = CaptureConfig::new(max_attempts, timeout_ms).map_err(FfiError::from)?;
    let gate = QualityGate::new(Score::new(min_quality_score).map_err(FfiError::from)?);
    let started = timestamp(started_at_ns)?;

    let mut guard = lock(sessions())?;
    if guard.len() >= MAX_LIVE_SESSIONS {
        return Err(invalid_state(
            "limite de sessões de captura abertas atingido",
        ));
    }
    let handle = next_id(&NEXT_HANDLE)?;
    let entry = Entry {
        session: AutoCaptureSession::new(config, gate, started),
        max_attempts,
        closed: false,
        tokens: VecDeque::new(),
    };
    guard.insert(handle, Arc::new(Mutex::new(entry)));
    Ok(handle)
}

fn lookup(handle: i64) -> Result<Arc<Mutex<Entry>>, FfiError> {
    if handle <= 0 {
        return Err(invalid_state("handle de captura inválido"));
    }
    lock(sessions())?
        .get(&handle)
        .cloned()
        .ok_or_else(|| invalid_state("handle de captura inexistente ou já fechado"))
}

fn open_entry(entry: &Mutex<Entry>) -> Result<MutexGuard<'_, Entry>, FfiError> {
    let guard = lock(entry)?;
    if guard.closed {
        return Err(invalid_state("sessão de captura já fechada"));
    }
    Ok(guard)
}

fn decode_issues(codes: &[i32]) -> Result<Vec<CaptureIssue>, FfiError> {
    if codes.len() > MAX_ISSUES_PER_CALL {
        return Err(invalid_signal(format!(
            "no máximo {MAX_ISSUES_PER_CALL} issues por chamada"
        )));
    }
    codes
        .iter()
        .map(|&code| {
            usize::try_from(code)
                .ok()
                .and_then(|index| ISSUES.get(index).copied())
                .ok_or_else(|| invalid_signal(format!("código de issue desconhecido: {code}")))
        })
        .collect()
}

/// Feeds one already-computed observation to the session.
///
/// `score` and `issues` are read only for [`OBSERVATION_SINGLE_FACE`]; the assessment origin is
/// always [`SignalOrigin::Heuristic`].
///
/// # Errors
///
/// Returns `InvalidSignalValue` for an unknown kind, invalid score or issue code, and
/// `InvalidCaptureState` for invalid/closed handles, clock regression or terminal sessions.
pub fn observe(
    handle: i64,
    kind: i32,
    score: f32,
    issues: &[i32],
    now_ns: i64,
) -> Result<Vec<i64>, FfiError> {
    let observation = match kind {
        OBSERVATION_NO_FACE => CaptureObservation::NoFace,
        OBSERVATION_MULTIPLE_FACES => CaptureObservation::MultipleFaces,
        OBSERVATION_SINGLE_FACE => CaptureObservation::SingleFace(QualityAssessment::new(
            Score::new(score).map_err(FfiError::from)?,
            decode_issues(issues)?,
            SignalOrigin::Heuristic,
        )),
        other => {
            return Err(invalid_signal(format!(
                "tipo de observação desconhecido: {other}"
            )));
        }
    };
    let now = timestamp(now_ns)?;
    let entry = lookup(handle)?;
    let mut guard = open_entry(&entry)?;
    let update = guard
        .session
        .observe(observation, now)
        .map_err(FfiError::from)?;
    let token = match update.selection() {
        FrameSelection::SelectedForProcessing(id) => register_token(handle, &mut guard, id)?,
        _ => 0,
    };
    encode_update(&update, token)
}

fn register_token(handle: i64, entry: &mut Entry, id: &SelectionId) -> Result<i64, FfiError> {
    let token = next_id(&NEXT_TOKEN)?;
    let mut registry = lock(tokens())?;
    registry.insert(token, (handle, id.clone()));
    entry.tokens.push_back(token);
    while entry.tokens.len() > MAX_TOKENS_PER_SESSION {
        if let Some(oldest) = entry.tokens.pop_front() {
            registry.remove(&oldest);
        }
    }
    Ok(token)
}

fn resolve_token(token: i64) -> Result<SelectionId, FfiError> {
    if token <= 0 {
        return Err(invalid_state("token de seleção inválido"));
    }
    lock(tokens())?
        .get(&token)
        .map(|(_, id)| id.clone())
        .ok_or_else(|| invalid_state("token de seleção desconhecido, expirado ou fechado"))
}

/// Advances the session clock without a frame.
///
/// # Errors
///
/// Returns `InvalidCaptureState` for invalid/closed handles or clock regression.
pub fn advance_time(handle: i64, now_ns: i64) -> Result<Vec<i64>, FfiError> {
    let now = timestamp(now_ns)?;
    let entry = lookup(handle)?;
    let mut guard = open_entry(&entry)?;
    let update = guard.session.advance_time(now).map_err(FfiError::from)?;
    encode_update(&update, 0)
}

/// Reports successful downstream processing of the selection identified by `token`.
///
/// Tokens issued by another session are handed to the core, which rejects them.
///
/// # Errors
///
/// Returns `InvalidCaptureState` for invalid/closed handles, unknown, stale or foreign tokens,
/// terminal sessions or clock regression.
pub fn complete_processing(handle: i64, token: i64, now_ns: i64) -> Result<Vec<i64>, FfiError> {
    let now = timestamp(now_ns)?;
    let selection = resolve_token(token)?;
    let entry = lookup(handle)?;
    let mut guard = open_entry(&entry)?;
    let update = guard
        .session
        .complete_processing(&selection, now)
        .map_err(FfiError::from)?;
    encode_update(&update, 0)
}

/// Reports failed downstream processing of the selection identified by `token`.
///
/// # Errors
///
/// Same as [`complete_processing`], plus `InvalidSignalValue` for invalid issue codes.
pub fn record_processing_failure(
    handle: i64,
    token: i64,
    issues: &[i32],
    now_ns: i64,
) -> Result<Vec<i64>, FfiError> {
    let now = timestamp(now_ns)?;
    let issues = decode_issues(issues)?;
    let selection = resolve_token(token)?;
    let entry = lookup(handle)?;
    let mut guard = open_entry(&entry)?;
    let update = guard
        .session
        .record_processing_failure(&selection, issues, now)
        .map_err(FfiError::from)?;
    encode_update(&update, 0)
}

/// Returns `[version, state…, attempts_used, max_attempts]`.
///
/// # Errors
///
/// Returns `InvalidCaptureState` for invalid/closed handles or unknown core states.
pub fn state(handle: i64) -> Result<Vec<i64>, FfiError> {
    let entry = lookup(handle)?;
    let guard = open_entry(&entry)?;
    let mut out = vec![ENCODING_VERSION];
    encode_state(guard.session.state(), &mut out)?;
    out.push(i64::from(guard.session.attempts_used()));
    out.push(i64::from(guard.max_attempts));
    Ok(out)
}

/// Closes a session idempotently and drops all of its selection tokens.
///
/// Calls already holding the session finish first; later calls fail with `InvalidCaptureState`.
pub fn close(handle: i64) {
    if handle <= 0 {
        return;
    }
    let removed = sessions()
        .lock()
        .ok()
        .and_then(|mut guard| guard.remove(&handle));
    let Some(entry) = removed else {
        return;
    };
    // Entry before TOKENS, as everywhere else. A poisoned entry still has its tokens purged.
    let mut guard = match entry.lock() {
        Ok(guard) => guard,
        Err(poisoned) => poisoned.into_inner(),
    };
    guard.closed = true;
    if let Ok(mut registry) = tokens().lock() {
        for token in guard.tokens.drain(..) {
            registry.remove(&token);
        }
    }
}

fn encode_update(update: &CaptureUpdate, token: i64) -> Result<Vec<i64>, FfiError> {
    let mut out = vec![ENCODING_VERSION, token];
    let count = i64::try_from(update.events().len())
        .map_err(|_| invalid_state("número de eventos excede o limite"))?;
    out.push(count);
    for event in update.events() {
        match event {
            CaptureEvent::StateChanged {
                from,
                to,
                timestamp_ns,
            } => {
                out.extend([EVENT_STATE_CHANGED, encode_ts(*timestamp_ns)?]);
                encode_state(from, &mut out)?;
                encode_state(to, &mut out)?;
            }
            CaptureEvent::IssuesUpdated {
                issues,
                timestamp_ns,
            } => {
                out.extend([EVENT_ISSUES_UPDATED, encode_ts(*timestamp_ns)?]);
                encode_issues(issues, &mut out)?;
            }
            CaptureEvent::AttemptRecorded {
                attempt,
                max_attempts,
                accepted,
                timestamp_ns,
            } => out.extend([
                EVENT_ATTEMPT_RECORDED,
                encode_ts(*timestamp_ns)?,
                i64::from(*attempt),
                i64::from(*max_attempts),
                i64::from(*accepted),
            ]),
            CaptureEvent::SessionEnded {
                state,
                timestamp_ns,
            } => {
                out.extend([EVENT_SESSION_ENDED, encode_ts(*timestamp_ns)?]);
                encode_state(state, &mut out)?;
            }
            _ => return Err(invalid_state("evento de captura desconhecido pela ponte")),
        }
    }
    Ok(out)
}

fn encode_ts(timestamp_ns: u64) -> Result<i64, FfiError> {
    i64::try_from(timestamp_ns).map_err(|_| invalid_state("timestamp excede o limite do JNI"))
}

fn encode_issues(issues: &[CaptureIssue], out: &mut Vec<i64>) -> Result<(), FfiError> {
    let count =
        i64::try_from(issues.len()).map_err(|_| invalid_state("issues excedem o limite"))?;
    out.push(count);
    for issue in issues {
        let index = ISSUES
            .iter()
            .position(|known| known == issue)
            .ok_or_else(|| invalid_state("issue de captura desconhecida pela ponte"))?;
        out.push(i64::try_from(index).map_err(|_| invalid_state("índice de issue inválido"))?);
    }
    Ok(())
}

/// State codes in the encoded layout.
#[allow(missing_docs)]
pub mod state_code {
    pub const IDLE: i64 = 0;
    pub const DETECTING: i64 = 1;
    pub const GUIDING: i64 = 2;
    pub const READY: i64 = 3;
    pub const CAPTURED: i64 = 4;
    pub const TIMED_OUT: i64 = 5;
    pub const ATTEMPTS_EXHAUSTED: i64 = 6;
    pub const FAILED: i64 = 7;
}

fn encode_state(state: &CaptureState, out: &mut Vec<i64>) -> Result<(), FfiError> {
    let (code, aux, issues): (i64, i64, &[CaptureIssue]) = match state {
        CaptureState::Idle => (state_code::IDLE, 0, &[]),
        CaptureState::Detecting => (state_code::DETECTING, 0, &[]),
        CaptureState::Guiding(issues) => (state_code::GUIDING, 0, issues),
        CaptureState::Ready => (state_code::READY, 0, &[]),
        CaptureState::Captured => (state_code::CAPTURED, 0, &[]),
        CaptureState::TimedOut => (state_code::TIMED_OUT, 0, &[]),
        CaptureState::AttemptsExhausted => (state_code::ATTEMPTS_EXHAUSTED, 0, &[]),
        CaptureState::Failed(code) => (state_code::FAILED, i64::from(code.numeric_code()), &[]),
        _ => return Err(invalid_state("estado de captura desconhecido pela ponte")),
    };
    out.extend([code, aux]);
    encode_issues(issues, out)
}
