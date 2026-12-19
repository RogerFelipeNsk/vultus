package com.vultus.demo.autocapture

import com.vultus.demo.FramePreprocessor
import com.vultus.demo.PreprocessedFrameOutcome
import com.vultus.demo.RawCameraFrame
import com.vultus.demo.RealVultusPreprocessor
import com.vultus.demo.UprightBox
import com.vultus.demo.VultusFrameAdapter
import com.vultus.sdk.AutoCaptureConfig
import com.vultus.sdk.AutoCaptureSession
import com.vultus.sdk.CaptureEvent
import com.vultus.sdk.CaptureIssue
import com.vultus.sdk.CaptureObservation
import com.vultus.sdk.CaptureState
import com.vultus.sdk.CaptureUpdate
import com.vultus.sdk.SelectionToken

/**
 * Minimal view of the native session used by [AutoCaptureCoordinator]; production uses
 * [SdkAutoCaptureBackend]. Unit tests may script replies, but must not re-implement capture rules.
 */
interface AutoCaptureBackend : AutoCloseable {
    fun observe(observation: CaptureObservation, nowNs: Long): CaptureUpdate
    fun advanceTime(nowNs: Long): CaptureUpdate
    fun completeProcessing(selection: SelectionToken, nowNs: Long): CaptureUpdate
    fun recordProcessingFailure(selection: SelectionToken, nowNs: Long): CaptureUpdate
    override fun close()
}

/** Opens one backend per capture session. */
fun interface AutoCaptureBackendFactory {
    fun open(config: AutoCaptureConfig, startedAtNs: Long): AutoCaptureBackend
}

/** Production backend: the real T15 `AutoCaptureSession` through Kotlin → JNI → Rust. */
class SdkAutoCaptureBackend(private val session: AutoCaptureSession) : AutoCaptureBackend {
    override fun observe(observation: CaptureObservation, nowNs: Long) = session.observe(observation, nowNs)
    override fun advanceTime(nowNs: Long) = session.advanceTime(nowNs)
    override fun completeProcessing(selection: SelectionToken, nowNs: Long) =
        session.completeProcessing(selection, nowNs)
    override fun recordProcessingFailure(selection: SelectionToken, nowNs: Long) =
        session.recordProcessingFailure(selection, nowNs)
    override fun close() = session.close()

    companion object {
        val FACTORY = AutoCaptureBackendFactory { config, startedAtNs ->
            SdkAutoCaptureBackend(AutoCaptureSession.create(config, startedAtNs))
        }
    }
}

/**
 * Receives the selected frame while its camera buffer is still open (before `ImageProxy.close`).
 * Must not retain [frame] buffers after returning. Returns `true` when processing succeeded.
 */
fun interface SelectedFrameConsumer {
    fun consume(frame: RawCameraFrame, outcome: PreprocessedFrameOutcome): Boolean
}

/**
 * Demo consumer proving the selected buffer is the analyzed frame: it preprocesses the same planes
 * again and compares the non-biometric tensor digest and upright size. Nothing is stored or logged.
 */
class FrameIntegrityConsumer(
    preprocessor: FramePreprocessor = RealVultusPreprocessor,
) : SelectedFrameConsumer {
    private val adapter = VultusFrameAdapter(preprocessor)

    override fun consume(frame: RawCameraFrame, outcome: PreprocessedFrameOutcome): Boolean {
        val again = adapter.process(frame).analysis
        return again.tensorDigestFnv1a == outcome.analysis.tensorDigestFnv1a &&
            again.uprightWidth == outcome.analysis.uprightWidth &&
            again.uprightHeight == outcome.analysis.uprightHeight
    }
}

/** Display phase derived from the native [CaptureState]; no transition rule lives here. */
enum class AutoCapturePhase {
    INACTIVE,
    SEARCHING,
    GUIDING,
    PROCESSING,
    CAPTURED,
    TIMED_OUT,
    ATTEMPTS_EXHAUSTED,
    INTERRUPTED,
    ERROR,
}

enum class StopReason { USER, LIFECYCLE, ROTATION }

/** Immutable auto-capture UI snapshot (codes only, no biometric values). */
data class AutoCaptureUiState(
    val phase: AutoCapturePhase = AutoCapturePhase.INACTIVE,
    val issues: List<CaptureIssue> = emptyList(),
    val hints: Set<FramingHint> = emptySet(),
    val assessmentUnavailable: Boolean = false,
    val attemptsUsed: Int = 0,
    val maxAttempts: Int = 0,
    val remainingMs: Long? = null,
    val selectedFrames: Int = 0,
    val ignoredResponses: Int = 0,
    val stopReason: StopReason? = null,
    val errorMessage: String? = null,
) {
    val isTerminal: Boolean
        get() = phase == AutoCapturePhase.CAPTURED || phase == AutoCapturePhase.TIMED_OUT ||
            phase == AutoCapturePhase.ATTEMPTS_EXHAUSTED || phase == AutoCapturePhase.ERROR
}

/** Result of reporting a processing response. */
enum class ResponseOutcome { APPLIED, IGNORED_STALE, REJECTED_BY_SESSION }

/**
 * Binds one native auto-capture session to one camera session generation.
 *
 * - The clock is read inside [lock], so frame and ticker calls reach the native session in
 *   monotonic order even from different threads.
 * - [onAnalyzed] runs on the analysis thread while the frame buffer is open; the consumer runs
 *   outside [lock] but before the caller closes the frame.
 * - Calls for another generation, after [stop] or after a terminal state are ignored.
 * - Listeners are invoked outside [lock].
 */
class AutoCaptureCoordinator(
    private val config: AutoCaptureConfig,
    private val heuristic: FramingHeuristic = FramingHeuristic(),
    private val consumer: SelectedFrameConsumer = FrameIntegrityConsumer(),
    private val backendFactory: AutoCaptureBackendFactory = SdkAutoCaptureBackend.FACTORY,
    private val monotonicClockNs: () -> Long = System::nanoTime,
    private val onUiStateChanged: (AutoCaptureUiState) -> Unit = {},
    private val onTerminal: (Long, AutoCaptureUiState) -> Unit = { _, _ -> },
) {
    private val lock = Any()
    private var generation: Long = 0L
    private var backend: AutoCaptureBackend? = null
    private var startedAtNs: Long = 0L
    private var state = AutoCaptureUiState()

    fun currentState(): AutoCaptureUiState = synchronized(lock) { state }

    /**
     * Opens a fresh native session for camera [sessionGeneration], closing any previous one.
     *
     * @return `true` only if the native session is open; the caller must not bind the camera
     * otherwise.
     */
    fun start(sessionGeneration: Long): Boolean {
        val snapshot: AutoCaptureUiState
        var terminal = false
        synchronized(lock) {
            closeBackendLocked()
            generation = sessionGeneration
            val now = monotonicClockNs()
            state = try {
                backend = backendFactory.open(config, now)
                startedAtNs = now
                AutoCaptureUiState(
                    phase = AutoCapturePhase.SEARCHING,
                    maxAttempts = config.maxAttempts,
                    remainingMs = config.sessionTimeoutMs,
                )
            } catch (e: Exception) {
                terminal = true
                AutoCaptureUiState(phase = AutoCapturePhase.ERROR, errorMessage = safeMessage(e))
            }
            snapshot = state
        }
        onUiStateChanged(snapshot)
        if (terminal) onTerminal(sessionGeneration, snapshot)
        return !terminal
    }

    /** `true` while a native session is open for [sessionGeneration] and not terminal. */
    fun isActive(sessionGeneration: Long): Boolean = synchronized(lock) {
        backend != null && generation == sessionGeneration && !state.isTerminal
    }

    /**
     * Ends the session of [sessionGeneration] as [AutoCapturePhase.ERROR] (for example when the
     * camera could not be bound). Later frames and ticks are ignored until a new [start].
     */
    fun fail(sessionGeneration: Long, message: String) {
        val snapshot: AutoCaptureUiState
        synchronized(lock) {
            if (generation != sessionGeneration) return
            closeBackendLocked()
            generation = -1L
            state = state.copy(
                phase = AutoCapturePhase.ERROR,
                remainingMs = null,
                hints = emptySet(),
                issues = emptyList(),
                errorMessage = message,
            )
            snapshot = state
        }
        onUiStateChanged(snapshot)
    }

    /** Closes the native session; later frames, ticks and responses are ignored. Idempotent. */
    fun stop(reason: StopReason) {
        val snapshot: AutoCaptureUiState
        synchronized(lock) {
            val wasActive = backend != null
            closeBackendLocked()
            generation = -1L
            if (!wasActive) return
            state = state.copy(
                phase = AutoCapturePhase.INTERRUPTED,
                remainingMs = null,
                stopReason = reason,
                hints = emptySet(),
                issues = emptyList(),
            )
            snapshot = state
        }
        onUiStateChanged(snapshot)
    }

    /**
     * Shows that a previous session (for example one ended by rotation before the Activity was
     * recreated) was interrupted. Has no effect while a native session is open.
     */
    fun showInterrupted(reason: StopReason) {
        val snapshot: AutoCaptureUiState
        synchronized(lock) {
            if (backend != null) return
            state = AutoCaptureUiState(
                phase = AutoCapturePhase.INTERRUPTED,
                maxAttempts = config.maxAttempts,
                stopReason = reason,
            )
            snapshot = state
        }
        onUiStateChanged(snapshot)
    }

    /** Closes resources without emitting UI updates (Activity destroy). */
    fun release() = synchronized(lock) {
        closeBackendLocked()
        generation = -1L
    }

    /**
     * Feeds one analyzed frame. Must be called while [frame]'s buffers are still valid.
     *
     * @return `true` if this frame was selected and delivered to the consumer.
     */
    fun onAnalyzed(
        sessionGeneration: Long,
        frame: RawCameraFrame,
        outcome: PreprocessedFrameOutcome,
    ): Boolean {
        val framing = heuristic.evaluate(
            facesDetected = outcome.analysis.facesDetected,
            box = if (outcome.analysis.facesDetected > 0) {
                UprightBox(
                    outcome.analysis.topBoxX,
                    outcome.analysis.topBoxY,
                    outcome.analysis.topBoxW,
                    outcome.analysis.topBoxH,
                )
            } else {
                null
            },
            uprightWidth = outcome.analysis.uprightWidth,
            uprightHeight = outcome.analysis.uprightHeight,
        )
        val token = callNative(sessionGeneration) { session, now ->
            val update = framing.observation?.let { session.observe(it, now) } ?: session.advanceTime(now)
            state = state.copy(
                hints = if (framing.observation == null) emptySet() else framing.hints,
                assessmentUnavailable = framing.observation == null,
            )
            update
        } ?: return false

        val processed = try {
            consumer.consume(frame, outcome)
        } catch (_: Exception) {
            false
        }
        reportProcessingResult(sessionGeneration, token, processed)
        return true
    }

    /** Advances the native clock without frames (ticker); applies the timeout even with no camera. */
    fun tick() {
        val active = synchronized(lock) { generation }
        if (active > 0L) callNative(active) { session, now -> session.advanceTime(now) }
    }

    /**
     * Reports the processing result for [token]. Responses for an old generation, a stopped
     * session or a token the native session rejects (stale, repeated, foreign, after timeout) are
     * ignored without changing the current selection.
     */
    fun reportProcessingResult(
        sessionGeneration: Long,
        token: SelectionToken,
        success: Boolean,
    ): ResponseOutcome {
        var outcome = ResponseOutcome.IGNORED_STALE
        callNative(sessionGeneration, onNativeError = {
            outcome = ResponseOutcome.REJECTED_BY_SESSION
            state = state.copy(ignoredResponses = state.ignoredResponses + 1)
            true
        }) { session, now ->
            val update = if (success) {
                session.completeProcessing(token, now)
            } else {
                session.recordProcessingFailure(token, now)
            }
            outcome = ResponseOutcome.APPLIED
            update
        }
        if (outcome == ResponseOutcome.IGNORED_STALE) {
            synchronized(lock) { state = state.copy(ignoredResponses = state.ignoredResponses + 1) }
        }
        return outcome
    }

    /**
     * Runs [call] under [lock] for the active generation and applies its events. Returns the
     * selection token of the update, or `null`. Native errors either go to [onNativeError]
     * (returning `true` keeps the session) or end the session as [AutoCapturePhase.ERROR].
     */
    private fun callNative(
        sessionGeneration: Long,
        onNativeError: (Exception) -> Boolean = { false },
        call: (AutoCaptureBackend, Long) -> CaptureUpdate,
    ): SelectionToken? {
        var snapshot: AutoCaptureUiState? = null
        var terminal = false
        var token: SelectionToken? = null
        synchronized(lock) {
            val session = backend
            if (session == null || sessionGeneration != generation || state.isTerminal) return null
            val now = monotonicClockNs()
            try {
                val update = call(session, now)
                applyLocked(update, now)
                token = update.selection
                if (token != null) {
                    state = state.copy(selectedFrames = state.selectedFrames + 1)
                }
            } catch (e: Exception) {
                if (!onNativeError(e)) {
                    state = state.copy(
                        phase = AutoCapturePhase.ERROR,
                        remainingMs = null,
                        errorMessage = safeMessage(e),
                    )
                }
            }
            terminal = state.isTerminal
            if (terminal) closeBackendLocked()
            snapshot = state
        }
        snapshot?.let { current ->
            onUiStateChanged(current)
            if (terminal) onTerminal(sessionGeneration, current)
        }
        return token
    }

    private fun applyLocked(update: CaptureUpdate, now: Long) {
        var next = state
        for (event in update.events) {
            next = when (event) {
                is CaptureEvent.IssuesUpdated -> next.copy(issues = event.issues)
                is CaptureEvent.StateChanged -> next.copy(phase = phaseOf(event.to))
                is CaptureEvent.AttemptRecorded -> next.copy(
                    attemptsUsed = event.attempt,
                    maxAttempts = event.maxAttempts,
                )
                is CaptureEvent.SessionEnded -> next.copy(phase = phaseOf(event.state))
            }
        }
        val elapsedMs = (now - startedAtNs).coerceAtLeast(0L) / 1_000_000L
        state = next.copy(
            remainingMs = if (next.isTerminal) null else (config.sessionTimeoutMs - elapsedMs).coerceAtLeast(0L),
        )
    }

    private fun closeBackendLocked() {
        val previous = backend
        backend = null
        try {
            previous?.close()
        } catch (_: Exception) {
            // Closing is idempotent and must never escape lifecycle callbacks.
        }
    }

    private companion object {
        fun phaseOf(state: CaptureState): AutoCapturePhase = when (state) {
            CaptureState.Idle, CaptureState.Detecting -> AutoCapturePhase.SEARCHING
            is CaptureState.Guiding -> AutoCapturePhase.GUIDING
            CaptureState.Ready -> AutoCapturePhase.PROCESSING
            CaptureState.Captured -> AutoCapturePhase.CAPTURED
            CaptureState.TimedOut -> AutoCapturePhase.TIMED_OUT
            CaptureState.AttemptsExhausted -> AutoCapturePhase.ATTEMPTS_EXHAUSTED
            is CaptureState.Failed -> AutoCapturePhase.ERROR
        }

        fun safeMessage(e: Exception): String =
            e.message?.takeIf { it.isNotBlank() } ?: "Falha na sessão de captura automática."
    }
}
