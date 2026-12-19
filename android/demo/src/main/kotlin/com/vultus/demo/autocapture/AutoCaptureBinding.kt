package com.vultus.demo.autocapture

import com.vultus.demo.CaptureSessionController
import java.util.concurrent.atomic.AtomicBoolean

/** Result of [CameraBindGuard.bind]. */
sealed class BindResult {
    /** Camera use cases were bound for [sessionId]. */
    data class Bound(val sessionId: Long) : BindResult()

    /** Stop/pause/rotation happened first; nothing was bound. */
    object Stale : BindResult()

    /** The native automatic-capture session could not be opened; nothing was bound. */
    object AutoStartFailed : BindResult()

    /** Binding threw; the camera session and any automatic-capture session were closed. */
    object BindFailed : BindResult()
}

/**
 * Orders camera activation, the automatic-capture session and the CameraX bind so that:
 * - no camera is bound unless the controller session (and, in automatic mode, the native
 *   session) is still active right before binding;
 * - a failed bind ends both the camera session and the automatic-capture session of that
 *   generation, so no frame, tick or UI path resumes capture until an explicit new start.
 */
class CameraBindGuard(
    private val controller: CaptureSessionController,
    private val autoCoordinator: AutoCaptureCoordinator,
) {
    fun bind(token: Long, autoCapture: Boolean, bindCamera: (sessionId: Long) -> Unit): BindResult {
        val sessionId = controller.activateCameraSession(token) ?: return BindResult.Stale
        if (autoCapture && !autoCoordinator.start(sessionId)) {
            controller.onCameraInitializationError(token, AUTO_START_FAILED)
            return BindResult.AutoStartFailed
        }
        val stillActive = controller.canBindCamera(token) &&
            controller.currentSessionId() == sessionId &&
            (!autoCapture || autoCoordinator.isActive(sessionId))
        if (!stillActive) {
            if (autoCapture) autoCoordinator.stop(StopReason.LIFECYCLE)
            return BindResult.Stale
        }
        return try {
            bindCamera(sessionId)
            BindResult.Bound(sessionId)
        } catch (_: Throwable) {
            if (autoCapture) autoCoordinator.fail(sessionId, BIND_FAILED)
            controller.onCameraInitializationError(token, BIND_FAILED)
            BindResult.BindFailed
        }
    }

    companion object {
        const val AUTO_START_FAILED = "Não foi possível iniciar a captura automática."
        const val BIND_FAILED = "Falha ao vincular prévia e análise CameraX."
    }
}

/**
 * Delivers UI updates by re-reading the **current** state when the posted task runs, so a
 * delayed snapshot from the analysis or clock thread can never overwrite a newer stop, restart
 * or terminal state. Notifications that arrive while a render is pending are coalesced.
 */
class LatestStatePublisher<T>(
    private val post: (Runnable) -> Unit,
    private val current: () -> T,
    private val render: (T) -> Unit,
) {
    private val pending = AtomicBoolean(false)

    fun notifyChanged() {
        if (!pending.compareAndSet(false, true)) return
        post(
            Runnable {
                pending.set(false)
                render(current())
            },
        )
    }
}
