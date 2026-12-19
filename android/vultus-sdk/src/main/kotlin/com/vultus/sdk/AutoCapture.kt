package com.vultus.sdk

import java.io.Closeable
import java.util.concurrent.atomic.AtomicLong

/**
 * Guidance issues mirrored from `vultus_core::capture::CaptureIssue` (`REQ-CAP-004`).
 *
 * [nativeCode] is the stable index used by the JNI bridge; [guidanceCode] is the core's stable
 * machine-readable code. Map either to localized UI text.
 */
enum class CaptureIssue(internal val nativeCode: Int, val guidanceCode: String) {
    FACE_OUT_OF_FRAME(0, "FACE_OUT_OF_FRAME"),
    INADEQUATE_DISTANCE(1, "INADEQUATE_DISTANCE"),
    INSUFFICIENT_LIGHTING(2, "INSUFFICIENT_LIGHTING"),
    EXCESSIVE_MOTION(3, "EXCESSIVE_MOTION"),
    MULTIPLE_FACES(4, "MULTIPLE_FACES"),
    EYES_CLOSED(5, "EYES_CLOSED"),
    INADEQUATE_ANGLE(6, "INADEQUATE_ANGLE"),
    GLARE_OR_OCCLUSION(7, "GLARE_OR_OCCLUSION"),
    QUALITY_BELOW_THRESHOLD(8, "QUALITY_BELOW_THRESHOLD"),
    ;

    internal companion object {
        private val byCode = entries.associateBy { it.nativeCode }

        fun fromNative(code: Long): CaptureIssue =
            byCode[code.toInt().takeIf { it.toLong() == code }]
                ?: throw AutoCaptureEncoding.malformed("issue desconhecida: $code")
    }
}

/**
 * Caller-computed quality evaluation for one face (`REQ-CAP-001`).
 *
 * There is no approval flag: the native `QualityGate` decides from [score] and [issues]. The JNI
 * bridge always tags this assessment as a deterministic heuristic signal.
 *
 * @property score value in `[0, 1]`; validated natively.
 */
data class QualityAssessment(
    val score: Float,
    val issues: List<CaptureIssue> = emptyList(),
)

/**
 * Already-computed observation of the current frame. A single face always carries an assessment.
 */
sealed class CaptureObservation {
    /** No face in the frame. */
    object NoFace : CaptureObservation()

    /** More than one face in the frame. */
    object MultipleFaces : CaptureObservation()

    /** Exactly one face, evaluated by the caller's pipeline. */
    data class SingleFace(val assessment: QualityAssessment) : CaptureObservation()
}

/**
 * Capture state mirrored from `vultus_core::capture::CaptureState` (`REQ-CAP-006`).
 */
sealed class CaptureState {
    object Idle : CaptureState()
    object Detecting : CaptureState()
    data class Guiding(val issues: List<CaptureIssue>) : CaptureState()
    object Ready : CaptureState()
    object Captured : CaptureState()
    object TimedOut : CaptureState()
    object AttemptsExhausted : CaptureState()
    data class Failed(val numericCode: Int) : CaptureState()

    /** `true` for states that end the session. */
    val isTerminal: Boolean
        get() = this is Captured || this is TimedOut || this is AttemptsExhausted || this is Failed
}

/**
 * Ordered capture events; none carries image, score, box or other biometric data.
 */
sealed class CaptureEvent {
    abstract val timestampNs: Long

    data class StateChanged(val from: CaptureState, val to: CaptureState, override val timestampNs: Long) :
        CaptureEvent()

    /** Full replacement of active guidance; an empty list clears stale feedback. */
    data class IssuesUpdated(val issues: List<CaptureIssue>, override val timestampNs: Long) : CaptureEvent()

    /** A downstream processing result consumed an attempt. `accepted` means capture handoff done. */
    data class AttemptRecorded(
        val attempt: Int,
        val maxAttempts: Int,
        val accepted: Boolean,
        override val timestampNs: Long,
    ) : CaptureEvent()

    /** Terminal end of the session, emitted once. */
    data class SessionEnded(val state: CaptureState, override val timestampNs: Long) : CaptureEvent()
}

/**
 * Opaque reference to one selected frame, valid only for the session that issued it.
 *
 * Pass it back to [AutoCaptureSession.completeProcessing] or
 * [AutoCaptureSession.recordProcessingFailure]. It holds no frame, score or biometric data.
 */
class SelectionToken internal constructor(internal val value: Long) {
    override fun equals(other: Any?): Boolean = other is SelectionToken && other.value == value

    override fun hashCode(): Int = value.hashCode()

    override fun toString(): String = "SelectionToken(..)"
}

/**
 * Result of one call: ordered [events] and, if this call selected its current frame, [selection].
 */
data class CaptureUpdate(
    val events: List<CaptureEvent>,
    val selection: SelectionToken?,
)

/**
 * Limits for an [AutoCaptureSession]. Values are validated natively; this SDK defines no
 * product thresholds.
 */
data class AutoCaptureConfig(
    val maxAttempts: Int,
    val sessionTimeoutMs: Long,
    val minQualityScore: Float,
)

/**
 * Snapshot of the native session state and attempt counters.
 */
data class AutoCaptureSnapshot(
    val state: CaptureState,
    val attemptsUsed: Int,
    val maxAttempts: Int,
)

/**
 * Kotlin handle to the native `vultus_core::auto_capture::AutoCaptureSession` (T15).
 *
 * All state, attempt, deadline and selection rules live in Rust; this class only forwards calls.
 * Timestamps must come from one monotonic nanosecond clock (for example `System.nanoTime()`),
 * the same one used for `startedAtNs`. A selection is not authentication, liveness proof,
 * enrollment or persistence.
 *
 * Thread-safe; [close] is idempotent, and calls after it throw [VultusException]
 * (`VLT_INVALID_CAPTURE_STATE`).
 */
class AutoCaptureSession private constructor(handle: Long) : Closeable {
    private val nativeHandle = AtomicLong(handle)

    /**
     * Feeds one already-computed observation taken at [nowNs].
     *
     * @throws VultusException on invalid score/issues, clock regression, closed or ended session.
     */
    @Throws(VultusException::class)
    fun observe(observation: CaptureObservation, nowNs: Long): CaptureUpdate {
        val handle = requireOpen()
        val encoded = when (observation) {
            CaptureObservation.NoFace ->
                VultusNative.nativeAutoCaptureObserve(handle, KIND_NO_FACE, 0f, null, nowNs)
            CaptureObservation.MultipleFaces ->
                VultusNative.nativeAutoCaptureObserve(handle, KIND_MULTIPLE_FACES, 0f, null, nowNs)
            is CaptureObservation.SingleFace -> VultusNative.nativeAutoCaptureObserve(
                handle,
                KIND_SINGLE_FACE,
                observation.assessment.score,
                observation.assessment.issues.toNative(),
                nowNs,
            )
        }
        return AutoCaptureEncoding.decodeUpdate(encoded)
    }

    /**
     * Advances the session clock without a frame; ends the session at the inclusive deadline.
     *
     * @throws VultusException on clock regression or closed session.
     */
    @Throws(VultusException::class)
    fun advanceTime(nowNs: Long): CaptureUpdate =
        AutoCaptureEncoding.decodeUpdate(VultusNative.nativeAutoCaptureAdvanceTime(requireOpen(), nowNs))

    /**
     * Reports that downstream processing of [selection] finished. Ends the capture as `Captured`.
     *
     * @throws VultusException for stale, repeated or foreign tokens, ended or closed sessions.
     */
    @Throws(VultusException::class)
    fun completeProcessing(selection: SelectionToken, nowNs: Long): CaptureUpdate =
        AutoCaptureEncoding.decodeUpdate(
            VultusNative.nativeAutoCaptureCompleteProcessing(requireOpen(), selection.value, nowNs),
        )

    /**
     * Reports that downstream processing of [selection] failed, consuming one attempt.
     *
     * @throws VultusException for stale, repeated or foreign tokens, ended or closed sessions.
     */
    @Throws(VultusException::class)
    @JvmOverloads
    fun recordProcessingFailure(
        selection: SelectionToken,
        nowNs: Long,
        issues: List<CaptureIssue> = emptyList(),
    ): CaptureUpdate = AutoCaptureEncoding.decodeUpdate(
        VultusNative.nativeAutoCaptureRecordProcessingFailure(
            requireOpen(),
            selection.value,
            issues.toNative(),
            nowNs,
        ),
    )

    /**
     * Reads the current native state and attempt counters.
     *
     * @throws VultusException if the session is closed.
     */
    @Throws(VultusException::class)
    fun snapshot(): AutoCaptureSnapshot =
        AutoCaptureEncoding.decodeSnapshot(VultusNative.nativeAutoCaptureState(requireOpen()))

    override fun close() {
        val handle = nativeHandle.getAndSet(0L)
        if (handle != 0L) {
            VultusNative.nativeAutoCaptureClose(handle)
        }
    }

    private fun requireOpen(): Long {
        val handle = nativeHandle.get()
        if (handle == 0L) {
            throw VultusException(
                numericCode = INVALID_CAPTURE_STATE_CODE,
                codeStr = INVALID_CAPTURE_STATE_STR,
                message = "AutoCaptureSession já foi fechada",
                actionableHint = null,
            )
        }
        return handle
    }

    companion object {
        private const val KIND_NO_FACE = 0
        private const val KIND_MULTIPLE_FACES = 1
        private const val KIND_SINGLE_FACE = 2
        internal const val INVALID_CAPTURE_STATE_CODE = 2004
        internal const val INVALID_CAPTURE_STATE_STR = "VLT_INVALID_CAPTURE_STATE"

        /**
         * Opens a native session starting at [startedAtNs] (monotonic nanoseconds).
         *
         * @throws VultusException on invalid limits, quality cut-off or start time.
         */
        @JvmStatic
        @Throws(VultusException::class)
        fun create(config: AutoCaptureConfig, startedAtNs: Long): AutoCaptureSession =
            AutoCaptureSession(
                VultusNative.nativeAutoCaptureCreate(
                    config.maxAttempts,
                    config.sessionTimeoutMs,
                    config.minQualityScore,
                    startedAtNs,
                ),
            )

        /** Diagnostic `[open sessions, retained tokens]` for leak tests. */
        @JvmStatic
        fun liveNativeCounts(): LongArray = VultusNative.nativeAutoCaptureLiveCounts()

        private fun List<CaptureIssue>.toNative(): IntArray? =
            if (isEmpty()) null else IntArray(size) { this[it].nativeCode }
    }
}

/**
 * Bounds-checked decoder for the bridge's versioned `long[]` layout
 * (`crates/vultus-ffi/src/auto_capture_bridge.rs`).
 */
internal object AutoCaptureEncoding {
    private const val VERSION = 1L
    private const val MAX_EVENTS = 16L
    private const val MAX_ISSUES = 16L

    fun malformed(detail: String): VultusException = VultusException(
        numericCode = AutoCaptureSession.INVALID_CAPTURE_STATE_CODE,
        codeStr = AutoCaptureSession.INVALID_CAPTURE_STATE_STR,
        message = "resposta nativa de captura malformada: $detail",
        actionableHint = null,
    )

    private class Reader(private val data: LongArray) {
        private var pos = 0

        fun next(): Long {
            if (pos >= data.size) throw malformed("fim inesperado")
            return data[pos++]
        }

        fun finish() {
            if (pos != data.size) throw malformed("dados excedentes")
        }

        fun count(limit: Long): Int {
            val value = next()
            if (value < 0 || value > limit) throw malformed("contagem fora do limite: $value")
            return value.toInt()
        }

        fun int(): Int {
            val value = next()
            if (value < Int.MIN_VALUE || value > Int.MAX_VALUE) throw malformed("inteiro fora do limite")
            return value.toInt()
        }

        fun issues(): List<CaptureIssue> = List(count(MAX_ISSUES)) { CaptureIssue.fromNative(next()) }

        fun state(): CaptureState {
            val code = next()
            val aux = int()
            val issues = issues()
            return when (code) {
                0L -> CaptureState.Idle
                1L -> CaptureState.Detecting
                2L -> CaptureState.Guiding(issues)
                3L -> CaptureState.Ready
                4L -> CaptureState.Captured
                5L -> CaptureState.TimedOut
                6L -> CaptureState.AttemptsExhausted
                7L -> CaptureState.Failed(aux)
                else -> throw malformed("estado desconhecido: $code")
            }
        }
    }

    fun decodeUpdate(data: LongArray): CaptureUpdate {
        val reader = Reader(data)
        if (reader.next() != VERSION) throw malformed("versão")
        val token = reader.next()
        if (token < 0) throw malformed("token negativo")
        val events = List(reader.count(MAX_EVENTS)) {
            val kind = reader.next()
            val ts = reader.next()
            when (kind) {
                1L -> CaptureEvent.StateChanged(reader.state(), reader.state(), ts)
                2L -> CaptureEvent.IssuesUpdated(reader.issues(), ts)
                3L -> CaptureEvent.AttemptRecorded(
                    attempt = reader.int(),
                    maxAttempts = reader.int(),
                    accepted = when (reader.next()) {
                        0L -> false
                        1L -> true
                        else -> throw malformed("accepted inválido")
                    },
                    timestampNs = ts,
                )
                4L -> CaptureEvent.SessionEnded(reader.state(), ts)
                else -> throw malformed("evento desconhecido: $kind")
            }
        }
        reader.finish()
        return CaptureUpdate(events, if (token == 0L) null else SelectionToken(token))
    }

    fun decodeSnapshot(data: LongArray): AutoCaptureSnapshot {
        val reader = Reader(data)
        if (reader.next() != VERSION) throw malformed("versão")
        val state = reader.state()
        val used = reader.int()
        val max = reader.int()
        reader.finish()
        return AutoCaptureSnapshot(state, used, max)
    }
}
