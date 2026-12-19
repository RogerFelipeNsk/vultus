package com.vultus.demo

import java.util.concurrent.atomic.AtomicBoolean

/**
 * Distinct user-visible capture and analysis lifecycle states (AC2, AC3).
 */
enum class CaptureStatus {
    AWAITING_ACTION,
    STARTING,
    ACTIVE,
    STOPPED,
    PERMISSION_DENIED,
    CAMERA_UNAVAILABLE,
    MODEL_ERROR,
    ANALYSIS_ERROR,
}

/**
 * Action returned when the user initiates or resumes capture.
 */
enum class StartAction {
    REQUEST_PERMISSION,
    SHOW_SETTINGS_REQUIRED,
    MODEL_ERROR_BLOCKED,
    BIND_CAMERA,
}

/**
 * Result of executing the shared `try { extract -> process } finally { close }` frame pipeline.
 */
sealed class FrameExecutionOutcome {
    data class Accepted(val result: PreprocessedFrameOutcome) : FrameExecutionOutcome()
    data class Rejected(val message: String) : FrameExecutionOutcome()
    object IgnoredBusy : FrameExecutionOutcome()
    object IgnoredStale : FrameExecutionOutcome()
}

/**
 * Immutable UI snapshot delivered to the Activity at a throttled cadence.
 */
data class CaptureUiState(
    val status: CaptureStatus = CaptureStatus.AWAITING_ACTION,
    val acceptedFrames: Long = 0L,
    val uprightWidth: Int? = null,
    val uprightHeight: Int? = null,
    val lastLatencyNs: Long? = null,
    val p50LatencyNs: Long? = null,
    val p95LatencyNs: Long? = null,
    val p99LatencyNs: Long? = null,
    val facesDetected: Int = 0,
    val topBox: UprightBox? = null,
    val topConfidence: Float? = null,
    val sensorWidth: Int = 0,
    val sensorHeight: Int = 0,
    val rotationDegrees: Int = 0,
    val analyzedCrop: CropWindow? = null,
    val previewCrop: CropWindow? = null,
    val metrics: SessionMetricsSummary = SessionMetricsSummary(),
    val errorMessage: String? = null,
    val permissionBlocked: Boolean = false,
    val modelReady: Boolean = true,
    val isDetectorMode: Boolean = false,
) {
    val isCapturing: Boolean
        get() = status == CaptureStatus.STARTING || status == CaptureStatus.ACTIVE
}

/**
 * Pure-JVM session coordinator managing capture lifecycle, model readiness, session tokens,
 * single-flight analysis, per-session metrics (`30` warmup + `300` samples), throttled UI updates,
 * and deterministic resource closing in `finally` (AC1, AC2, AC4).
 *
 * Thread-safe across the UI thread and the single-thread CameraX analysis executor.
 */
class CaptureSessionController(
    adapter: VultusFrameAdapter = VultusFrameAdapter(),
    private val monotonicClockNs: () -> Long = System::nanoTime,
    private val uiThrottleNs: Long = DEFAULT_UI_THROTTLE_NS,
    private val metricsCollector: SessionMetricsCollector = SessionMetricsCollector(),
    modelReady: Boolean = true,
    initialModelError: String? = null,
    isDetectorMode: Boolean = false,
    private val onUiStateChanged: (CaptureUiState) -> Unit = {},
) {
    private val lock = Any()
    private val inFlight = AtomicBoolean(false)

    private var activeAdapter: VultusFrameAdapter = adapter
    private var sessionId: Long = 0L
    private var bindToken: Long = 0L
    private var desiredCapturing: Boolean = false
    private var hasAttemptedPermissionRequest: Boolean = false
    private var lastUiEmitNs: Long = Long.MIN_VALUE

    private var state: CaptureUiState = if (initialModelError != null || !modelReady) {
        CaptureUiState(
            status = CaptureStatus.MODEL_ERROR,
            errorMessage = initialModelError ?: "Modelo BlazeFace não carregado.",
            modelReady = false,
            isDetectorMode = isDetectorMode,
        )
    } else {
        CaptureUiState(
            modelReady = true,
            isDetectorMode = isDetectorMode,
        )
    }

    fun currentState(): CaptureUiState = synchronized(lock) { state }

    fun currentBindToken(): Long = synchronized(lock) { bindToken }

    fun currentSessionId(): Long = synchronized(lock) { sessionId }

    /**
     * Updates the backing [VultusFrameAdapter] and model readiness state after asynchronous
     * verification/loading (`AC1`).
     */
    fun updateEngineAdapter(
        newAdapter: VultusFrameAdapter?,
        isDetectorMode: Boolean,
        modelError: String? = null,
    ) {
        val snapshot: CaptureUiState
        synchronized(lock) {
            if (newAdapter != null && modelError == null) {
                activeAdapter = newAdapter
                val nextStatus = if (state.status == CaptureStatus.MODEL_ERROR) {
                    CaptureStatus.AWAITING_ACTION
                } else {
                    state.status
                }
                state = state.copy(
                    status = nextStatus,
                    errorMessage = if (nextStatus == CaptureStatus.AWAITING_ACTION) null else state.errorMessage,
                    modelReady = true,
                    isDetectorMode = isDetectorMode,
                )
            } else {
                desiredCapturing = false
                bindToken += 1L
                sessionId += 1L
                state = state.copy(
                    status = CaptureStatus.MODEL_ERROR,
                    facesDetected = 0,
                    topBox = null,
                    topConfidence = null,
                    errorMessage = modelError ?: "Modelo BlazeFace indisponível.",
                    modelReady = false,
                    isDetectorMode = isDetectorMode,
                )
            }
            snapshot = state
        }
        onUiStateChanged(snapshot)
    }

    /**
     * Handles user tap on "Iniciar detecção" / "Permitir câmera e iniciar" / "Tentar novamente".
     *
     * Never starts camera when model is not ready and never auto-triggers permission dialogs in a loop.
     */
    fun onUserStartRequested(hasCameraPermission: Boolean): Pair<StartAction, Long> {
        val snapshot: CaptureUiState
        val action: StartAction
        val token: Long
        synchronized(lock) {
            if (!state.modelReady) {
                desiredCapturing = false
                bindToken += 1L
                sessionId += 1L
                state = state.copy(
                    status = CaptureStatus.MODEL_ERROR,
                    facesDetected = 0,
                    topBox = null,
                    topConfidence = null,
                )
                action = StartAction.MODEL_ERROR_BLOCKED
                token = bindToken
                snapshot = state
            } else if (!hasCameraPermission) {
                if (state.permissionBlocked) {
                    desiredCapturing = false
                    bindToken += 1L
                    sessionId += 1L
                    action = StartAction.SHOW_SETTINGS_REQUIRED
                    token = bindToken
                    snapshot = state
                } else {
                    hasAttemptedPermissionRequest = true
                    desiredCapturing = true
                    bindToken += 1L
                    action = StartAction.REQUEST_PERMISSION
                    token = bindToken
                    snapshot = state
                }
            } else {
                resetSessionCountersLocked()
                desiredCapturing = true
                bindToken += 1L
                sessionId += 1L
                state = state.copy(
                    status = CaptureStatus.STARTING,
                    acceptedFrames = 0L,
                    uprightWidth = null,
                    uprightHeight = null,
                    lastLatencyNs = null,
                    p50LatencyNs = null,
                    p95LatencyNs = null,
                    p99LatencyNs = null,
                    facesDetected = 0,
                    topBox = null,
                    topConfidence = null,
                    metrics = metricsCollector.snapshot(),
                    permissionBlocked = false,
                    errorMessage = null,
                )
                action = StartAction.BIND_CAMERA
                token = bindToken
                snapshot = state
            }
        }
        onUiStateChanged(snapshot)
        return action to token
    }

    /**
     * Resumes capture cleanly after an Android configuration change (device rotation) only when
     * camera permission is already granted and the detector model is ready.
     */
    fun onConfigurationRotationResume(hasCameraPermission: Boolean): Long? {
        if (!hasCameraPermission) return null
        val (action, token) = onUserStartRequested(hasCameraPermission = true)
        return if (action == StartAction.BIND_CAMERA) token else null
    }

    /**
     * Handles the runtime permission launcher result for [requestToken].
     *
     * Ignores stale callbacks if the user stopped or paused before the dialog returned.
     */
    fun onPermissionResult(
        requestToken: Long,
        granted: Boolean,
        shouldShowRationale: Boolean,
    ): Boolean {
        val snapshot: CaptureUiState
        val shouldBind: Boolean
        synchronized(lock) {
            if (!desiredCapturing || requestToken != bindToken || !state.modelReady) {
                return false
            }
            if (granted) {
                resetSessionCountersLocked()
                state = state.copy(
                    status = CaptureStatus.STARTING,
                    acceptedFrames = 0L,
                    uprightWidth = null,
                    uprightHeight = null,
                    lastLatencyNs = null,
                    p50LatencyNs = null,
                    p95LatencyNs = null,
                    p99LatencyNs = null,
                    facesDetected = 0,
                    topBox = null,
                    topConfidence = null,
                    metrics = metricsCollector.snapshot(),
                    permissionBlocked = false,
                    errorMessage = null,
                )
                shouldBind = true
            } else {
                desiredCapturing = false
                bindToken += 1L
                sessionId += 1L
                val permanentlyDenied = hasAttemptedPermissionRequest && !shouldShowRationale
                state = state.copy(
                    status = CaptureStatus.PERMISSION_DENIED,
                    facesDetected = 0,
                    topBox = null,
                    topConfidence = null,
                    permissionBlocked = permanentlyDenied,
                    errorMessage = null,
                )
                shouldBind = false
            }
            snapshot = state
        }
        onUiStateChanged(snapshot)
        return shouldBind
    }

    /**
     * Refreshes permission state when returning from system settings (`onResume`).
     */
    fun onPermissionGrantedInSettings() {
        val snapshot: CaptureUiState
        synchronized(lock) {
            if (!state.permissionBlocked) {
                return
            }
            val nextStatus = if (state.modelReady) CaptureStatus.AWAITING_ACTION else CaptureStatus.MODEL_ERROR
            state = state.copy(
                status = nextStatus,
                permissionBlocked = false,
                errorMessage = if (state.modelReady) null else state.errorMessage,
            )
            snapshot = state
        }
        onUiStateChanged(snapshot)
    }

    /**
     * Validates that a delayed async `ProcessCameraProvider` callback still matches the
     * current intended bind [token], preventing camera reopening after stop/pause.
     */
    fun canBindCamera(token: Long): Boolean = synchronized(lock) {
        desiredCapturing && token == bindToken && state.modelReady
    }

    /**
     * Marks camera binding active for [token] and returns the active `sessionId`, or `null`
     * if stop/pause occurred while CameraX initialization was in flight.
     */
    fun activateCameraSession(token: Long): Long? {
        val snapshot: CaptureUiState
        val activeSession: Long
        synchronized(lock) {
            if (!desiredCapturing || token != bindToken || !state.modelReady) {
                return null
            }
            sessionId += 1L
            activeSession = sessionId
            lastUiEmitNs = Long.MIN_VALUE
            state = state.copy(
                status = CaptureStatus.ACTIVE,
                facesDetected = 0,
                topBox = null,
                topConfidence = null,
                errorMessage = null,
            )
            snapshot = state
        }
        onUiStateChanged(snapshot)
        return activeSession
    }

    /**
     * Marks front camera missing or unavailable on this device.
     */
    fun onCameraUnavailable(token: Long, message: String? = null) {
        val snapshot: CaptureUiState
        synchronized(lock) {
            if (token != bindToken) {
                return
            }
            desiredCapturing = false
            bindToken += 1L
            sessionId += 1L
            state = state.copy(
                status = CaptureStatus.CAMERA_UNAVAILABLE,
                facesDetected = 0,
                topBox = null,
                topConfidence = null,
                errorMessage = message,
            )
            snapshot = state
        }
        onUiStateChanged(snapshot)
    }

    /**
     * Records an initialization/binding failure safely without leaving capture active.
     */
    fun onCameraInitializationError(token: Long, safeMessage: String) {
        val snapshot: CaptureUiState
        synchronized(lock) {
            if (token != bindToken) {
                return
            }
            desiredCapturing = false
            bindToken += 1L
            sessionId += 1L
            state = state.copy(
                status = CaptureStatus.ANALYSIS_ERROR,
                facesDetected = 0,
                topBox = null,
                topConfidence = null,
                errorMessage = safeMessage,
            )
            snapshot = state
        }
        onUiStateChanged(snapshot)
    }

    /**
     * Stops capture explicitly (user stop button) or implicitly on lifecycle pause/stop/destroy.
     */
    fun stopCapture(byUser: Boolean) {
        val snapshot: CaptureUiState
        synchronized(lock) {
            val wasCapturing = desiredCapturing || state.isCapturing
            desiredCapturing = false
            bindToken += 1L
            sessionId += 1L
            if (!wasCapturing && !byUser) {
                return
            }
            val nextStatus = when {
                state.status == CaptureStatus.MODEL_ERROR -> CaptureStatus.MODEL_ERROR
                byUser -> CaptureStatus.STOPPED
                state.status == CaptureStatus.STARTING ||
                    state.status == CaptureStatus.ACTIVE ||
                    (state.status == CaptureStatus.ANALYSIS_ERROR && wasCapturing) ->
                    CaptureStatus.STOPPED
                else -> state.status
            }
            state = state.copy(
                status = nextStatus,
                facesDetected = 0,
                topBox = null,
                topConfidence = null,
            )
            snapshot = state
        }
        onUiStateChanged(snapshot)
    }

    /**
     * Shared production and test execution wrapper guaranteeing [frameResource] is closed
     * exactly once in `finally` — including extraction failures, adapter errors, busy skips,
     * and stale-session drops.
     *
     * [onAnalyzed] (optional, T16 automatic capture) runs only for an accepted frame of the
     * still-active session, synchronously and **before** [frameResource] is closed, so the frame's
     * buffers are valid during the call. Its failures never change the detection outcome. With
     * `null` (default) the continuous-detection path is unchanged.
     */
    fun analyzeCloseable(
        boundSessionId: Long,
        frameResource: AutoCloseable,
        onAnalyzed: ((RawCameraFrame, PreprocessedFrameOutcome) -> Unit)? = null,
        extract: () -> RawCameraFrame,
    ): FrameExecutionOutcome {
        var acquired = false
        try {
            if (!isSessionActive(boundSessionId)) {
                return FrameExecutionOutcome.IgnoredStale
            }
            if (!inFlight.compareAndSet(false, true)) {
                recordObservableBusyDrop(boundSessionId)
                return FrameExecutionOutcome.IgnoredBusy
            }
            acquired = true

            val adapterToUse = synchronized(lock) { activeAdapter }
            val rawFrame = extract()
            if (!isSessionActive(boundSessionId)) {
                return FrameExecutionOutcome.IgnoredStale
            }

            val outcome = adapterToUse.process(rawFrame)
            val recorded = recordSuccess(boundSessionId, outcome)
            if (onAnalyzed != null && recorded is FrameExecutionOutcome.Accepted && isSessionActive(boundSessionId)) {
                try {
                    onAnalyzed(rawFrame, outcome)
                } catch (_: Throwable) {
                    // Automatic capture handles its own errors; detection results stay valid.
                }
            }
            return recorded
        } catch (e: FrameAdapterException) {
            return recordFailure(boundSessionId, e.message)
        } catch (t: Throwable) {
            val safeMsg = t.message?.takeIf { it.isNotBlank() } ?: "Falha na leitura do frame."
            return recordFailure(boundSessionId, safeMsg)
        } finally {
            if (acquired) {
                inFlight.set(false)
            }
            try {
                frameResource.close()
            } catch (_: Throwable) {
                // Close errors must never escape analyzer finally block.
            }
        }
    }

    private fun isSessionActive(boundSessionId: Long): Boolean = synchronized(lock) {
        desiredCapturing &&
            state.modelReady &&
            boundSessionId == sessionId &&
            (state.status == CaptureStatus.ACTIVE ||
                state.status == CaptureStatus.STARTING ||
                state.status == CaptureStatus.ANALYSIS_ERROR)
    }

    private fun recordObservableBusyDrop(boundSessionId: Long) {
        var snapshotToEmit: CaptureUiState? = null
        synchronized(lock) {
            if (!desiredCapturing || boundSessionId != sessionId) {
                return
            }
            metricsCollector.recordObservableDrop()
            val summary = metricsCollector.snapshot()
            state = state.copy(metrics = summary)
            val now = monotonicClockNs()
            if (lastUiEmitNs == Long.MIN_VALUE || (now - lastUiEmitNs) >= uiThrottleNs) {
                lastUiEmitNs = now
                snapshotToEmit = state
            }
        }
        snapshotToEmit?.let(onUiStateChanged)
    }

    private fun recordSuccess(
        boundSessionId: Long,
        outcome: PreprocessedFrameOutcome,
    ): FrameExecutionOutcome {
        var snapshotToEmit: CaptureUiState? = null
        val accepted: FrameExecutionOutcome
        synchronized(lock) {
            if (!desiredCapturing || boundSessionId != sessionId || !state.modelReady) {
                return FrameExecutionOutcome.IgnoredStale
            }
            val now = monotonicClockNs()
            metricsCollector.recordSuccess(
                durationNs = outcome.latencyNs,
                timestampNowNs = now,
                uprightWidth = outcome.analysis.uprightWidth,
                uprightHeight = outcome.analysis.uprightHeight,
            )
            val summary = metricsCollector.snapshot()
            val previousFaces = state.facesDetected
            val previousStatus = state.status
            val newFaces = outcome.analysis.facesDetected
            val detectedBox = if (newFaces > 0) {
                UprightBox(
                    x = outcome.analysis.topBoxX,
                    y = outcome.analysis.topBoxY,
                    width = outcome.analysis.topBoxW,
                    height = outcome.analysis.topBoxH,
                )
            } else {
                null
            }
            val detectedConf = if (newFaces > 0) outcome.analysis.topConfidence else null

            state = state.copy(
                status = CaptureStatus.ACTIVE,
                acceptedFrames = summary.totalAccepted,
                uprightWidth = outcome.analysis.uprightWidth,
                uprightHeight = outcome.analysis.uprightHeight,
                lastLatencyNs = outcome.latencyNs,
                p50LatencyNs = msToNsOrNull(summary.p50Ms),
                p95LatencyNs = msToNsOrNull(summary.p95Ms),
                p99LatencyNs = msToNsOrNull(summary.p99Ms),
                facesDetected = newFaces,
                topBox = detectedBox,
                topConfidence = detectedConf,
                sensorWidth = outcome.sensorWidth,
                sensorHeight = outcome.sensorHeight,
                rotationDegrees = outcome.rotationDegrees,
                analyzedCrop = outcome.analyzedCrop,
                previewCrop = outcome.previewCrop,
                metrics = summary,
                errorMessage = null,
            )
            val shouldForce = previousFaces != newFaces ||
                previousStatus != CaptureStatus.ACTIVE ||
                summary.totalAccepted == 1L
            if (shouldForce || lastUiEmitNs == Long.MIN_VALUE || (now - lastUiEmitNs) >= uiThrottleNs) {
                lastUiEmitNs = now
                snapshotToEmit = state
            }
            accepted = FrameExecutionOutcome.Accepted(outcome)
        }
        snapshotToEmit?.let(onUiStateChanged)
        return accepted
    }

    private fun recordFailure(
        boundSessionId: Long,
        safeMessage: String,
    ): FrameExecutionOutcome {
        var snapshotToEmit: CaptureUiState? = null
        synchronized(lock) {
            if (!desiredCapturing || boundSessionId != sessionId) {
                return FrameExecutionOutcome.IgnoredStale
            }
            metricsCollector.recordError()
            val summary = metricsCollector.snapshot()
            state = state.copy(
                status = CaptureStatus.ANALYSIS_ERROR,
                facesDetected = 0,
                topBox = null,
                topConfidence = null,
                metrics = summary,
                errorMessage = safeMessage,
            )
            lastUiEmitNs = monotonicClockNs()
            snapshotToEmit = state
        }
        snapshotToEmit?.let(onUiStateChanged)
        return FrameExecutionOutcome.Rejected(safeMessage)
    }

    private fun resetSessionCountersLocked() {
        metricsCollector.reset()
        lastUiEmitNs = Long.MIN_VALUE
    }

    private fun msToNsOrNull(ms: Double?): Long? = ms?.let { (it * 1_000_000.0).toLong() }

    companion object {
        const val DEFAULT_UI_THROTTLE_NS: Long = 200_000_000L
    }
}
