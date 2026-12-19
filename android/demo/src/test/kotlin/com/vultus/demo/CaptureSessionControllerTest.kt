package com.vultus.demo

import com.vultus.sdk.FrameAnalysisResult
import com.vultus.sdk.VultusException
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import java.nio.ByteBuffer
import java.util.concurrent.atomic.AtomicInteger

class CaptureSessionControllerTest {
    private class TrackedCloseableFrame : AutoCloseable {
        val closeCount = AtomicInteger(0)

        override fun close() {
            closeCount.incrementAndGet()
        }
    }

    @Test
    fun `permission denial transitions cleanly and blocks prompt loop when permanently denied`() {
        val emissions = mutableListOf<CaptureUiState>()
        val controller = CaptureSessionController(onUiStateChanged = { emissions.add(it) })

        assertEquals(CaptureStatus.AWAITING_ACTION, controller.currentState().status)

        val (act1, tok1) = controller.onUserStartRequested(hasCameraPermission = false)
        assertEquals(StartAction.REQUEST_PERMISSION, act1)

        // First denial with rationale still available -> PERMISSION_DENIED, not blocked.
        val bind1 = controller.onPermissionResult(tok1, granted = false, shouldShowRationale = true)
        assertFalse(bind1)
        assertEquals(CaptureStatus.PERMISSION_DENIED, controller.currentState().status)
        assertFalse(controller.currentState().permissionBlocked)

        // User explicitly taps retry -> allowed to request once more.
        val (act2, tok2) = controller.onUserStartRequested(hasCameraPermission = false)
        assertEquals(StartAction.REQUEST_PERMISSION, act2)

        // Second denial with shouldShowRationale=false -> permanently blocked.
        val bind2 = controller.onPermissionResult(tok2, granted = false, shouldShowRationale = false)
        assertFalse(bind2)
        assertEquals(CaptureStatus.PERMISSION_DENIED, controller.currentState().status)
        assertTrue(controller.currentState().permissionBlocked)

        // Subsequent tap does NOT loop permission prompt.
        val (act3, _) = controller.onUserStartRequested(hasCameraPermission = false)
        assertEquals(StartAction.SHOW_SETTINGS_REQUIRED, act3)

        // Returning from settings with permission granted resets blocked state cleanly.
        controller.onPermissionGrantedInSettings()
        assertEquals(CaptureStatus.AWAITING_ACTION, controller.currentState().status)
        assertFalse(controller.currentState().permissionBlocked)
    }

    @Test
    fun `camera unavailable and delayed callback after stop do not reopen camera`() {
        val controller = CaptureSessionController()

        val (act1, tok1) = controller.onUserStartRequested(hasCameraPermission = true)
        assertEquals(StartAction.BIND_CAMERA, act1)
        assertTrue(controller.canBindCamera(tok1))

        // User stops before ProcessCameraProvider callback fires.
        controller.stopCapture(byUser = true)
        assertEquals(CaptureStatus.STOPPED, controller.currentState().status)
        assertFalse(controller.canBindCamera(tok1))
        assertNull(controller.activateCameraSession(tok1))

        // Also test delayed permission callback arriving after stop.
        val (actPerm, tokPerm) = controller.onUserStartRequested(hasCameraPermission = false)
        assertEquals(StartAction.REQUEST_PERMISSION, actPerm)
        controller.stopCapture(byUser = false)
        assertFalse(controller.onPermissionResult(tokPerm, granted = true, shouldShowRationale = false))
        assertEquals(CaptureStatus.STOPPED, controller.currentState().status)

        // Missing front camera reports CAMERA_UNAVAILABLE.
        val (_, tok2) = controller.onUserStartRequested(hasCameraPermission = true)
        controller.onCameraUnavailable(tok2)
        assertEquals(CaptureStatus.CAMERA_UNAVAILABLE, controller.currentState().status)
        assertFalse(controller.canBindCamera(tok2))
    }

    @Test
    fun `shared finally closes resource exactly once across extraction failure, sdk error, stale session, and valid frame`() {
        var nowNs = 1_000_000_000L
        var shouldThrowSdk = false
        val adapter = VultusFrameAdapter(
            preprocessor = { desc, _, _, _ ->
                if (shouldThrowSdk) {
                    throw VultusException(1001, "VLT_INVALID_FRAME", "bad frame", null)
                }
                FrameAnalysisResult(
                    uprightWidth = desc.width,
                    uprightHeight = desc.height,
                    tensorLen = 49152,
                    tensorDigestFnv1a = 42L,
                    facesDetected = 0,
                    topBoxX = 0f,
                    topBoxY = 0f,
                    topBoxW = 0f,
                    topBoxH = 0f,
                    topConfidence = 0f,
                    embedding = null,
                    embeddingDigestFnv1a = 0L,
                )
            },
            clockNs = { nowNs },
        )

        val emitted = mutableListOf<CaptureUiState>()
        val controller = CaptureSessionController(
            adapter = adapter,
            monotonicClockNs = { nowNs },
            uiThrottleNs = 200_000_000L,
            onUiStateChanged = { emitted.add(it) },
        )

        val (_, bindToken) = controller.onUserStartRequested(hasCameraPermission = true)
        val sessionId = requireNotNull(controller.activateCameraSession(bindToken))

        // 1. Extraction failure BEFORE adapter must close resource once and keep acceptedFrames = 0.
        val extractFailRes = TrackedCloseableFrame()
        val outExtractFail = controller.analyzeCloseable(sessionId, extractFailRes) {
            throw FrameAdapterException(
                FrameRejectionReason.INVALID_PLANE_COUNT,
                1001,
                "VLT_INVALID_FRAME",
                "Esperados 3 planos",
            )
        }
        assertTrue(outExtractFail is FrameExecutionOutcome.Rejected)
        assertEquals(1, extractFailRes.closeCount.get())
        assertEquals(0L, controller.currentState().acceptedFrames)
        assertEquals(CaptureStatus.ANALYSIS_ERROR, controller.currentState().status)

        // 2. SDK error during preprocessing must close resource once and keep acceptedFrames = 0.
        shouldThrowSdk = true
        val sdkFailRes = TrackedCloseableFrame()
        val outSdkFail = controller.analyzeCloseable(sessionId, sdkFailRes) {
            sampleRawFrame()
        }
        assertTrue(outSdkFail is FrameExecutionOutcome.Rejected)
        assertEquals(1, sdkFailRes.closeCount.get())
        assertEquals(0L, controller.currentState().acceptedFrames)

        // 3. Next valid frame succeeds, closes once, and increments acceptedFrames to 1.
        shouldThrowSdk = false
        val validRes1 = TrackedCloseableFrame()
        val outValid1 = controller.analyzeCloseable(sessionId, validRes1) {
            nowNs += 5_000_000L
            sampleRawFrame()
        }
        assertTrue(outValid1 is FrameExecutionOutcome.Accepted)
        assertEquals(1, validRes1.closeCount.get())
        assertEquals(1L, controller.currentState().acceptedFrames)
        assertEquals(CaptureStatus.ACTIVE, controller.currentState().status)
        assertEquals(4, controller.currentState().uprightWidth)
        assertEquals(2, controller.currentState().uprightHeight)

        // 4. Stale session frame (from old session or stopped mid-flight) is dropped and closed once.
        controller.stopCapture(byUser = true)
        val staleRes = TrackedCloseableFrame()
        val outStale = controller.analyzeCloseable(sessionId, staleRes) {
            sampleRawFrame()
        }
        assertTrue(outStale is FrameExecutionOutcome.IgnoredStale)
        assertEquals(1, staleRes.closeCount.get())
        assertEquals(1L, controller.currentState().acceptedFrames)
        assertEquals(CaptureStatus.STOPPED, controller.currentState().status)
    }

    @Test
    fun `model error blocks capture until ready, clears face box on no-face error stop, and resumes cleanly after rotation`() {
        var nowNs = 10_000_000_000L
        var returnFaces = 1
        var shouldThrow = false

        val adapter = VultusFrameAdapter(
            preprocessor = { desc, _, _, _ ->
                if (shouldThrow) {
                    throw VultusException(1001, "VLT_INVALID_FRAME", "bad frame", null)
                }
                FrameAnalysisResult(
                    uprightWidth = if (desc.rotation == com.vultus.sdk.Rotation.DEG_90) desc.height else desc.width,
                    uprightHeight = if (desc.rotation == com.vultus.sdk.Rotation.DEG_90) desc.width else desc.height,
                    tensorLen = 49152,
                    tensorDigestFnv1a = 7L,
                    facesDetected = returnFaces,
                    topBoxX = if (returnFaces > 0) 10f else 0f,
                    topBoxY = if (returnFaces > 0) 20f else 0f,
                    topBoxW = if (returnFaces > 0) 50f else 0f,
                    topBoxH = if (returnFaces > 0) 60f else 0f,
                    topConfidence = if (returnFaces > 0) 0.94f else 0f,
                    embedding = null,
                    embeddingDigestFnv1a = 0L,
                )
            },
            clockNs = { nowNs },
        )

        val controller = CaptureSessionController(
            adapter = adapter,
            monotonicClockNs = { nowNs },
            uiThrottleNs = 0L,
            modelReady = false,
            initialModelError = "Modelo ausente",
            isDetectorMode = true,
        )

        assertEquals(CaptureStatus.MODEL_ERROR, controller.currentState().status)
        val (blockedAct, _) = controller.onUserStartRequested(hasCameraPermission = true)
        assertEquals(StartAction.MODEL_ERROR_BLOCKED, blockedAct)

        controller.updateEngineAdapter(adapter, isDetectorMode = true, modelError = null)
        assertEquals(CaptureStatus.AWAITING_ACTION, controller.currentState().status)
        assertTrue(controller.currentState().modelReady)

        val (startAct, tok1) = controller.onUserStartRequested(hasCameraPermission = true)
        assertEquals(StartAction.BIND_CAMERA, startAct)
        val sid1 = requireNotNull(controller.activateCameraSession(tok1))

        // Face detected -> topBox populated
        nowNs += 10_000_000L
        controller.analyzeCloseable(sid1, TrackedCloseableFrame()) { sampleRawFrame(rotationDegrees = 0) }
        assertEquals(1, controller.currentState().facesDetected)
        assertEquals(10f, controller.currentState().topBox?.x)
        assertEquals(0.94f, controller.currentState().topConfidence)
        assertEquals(4, controller.currentState().uprightWidth)
        assertEquals(2, controller.currentState().uprightHeight)

        // No face -> topBox cleared
        returnFaces = 0
        nowNs += 10_000_000L
        controller.analyzeCloseable(sid1, TrackedCloseableFrame()) { sampleRawFrame(rotationDegrees = 0) }
        assertEquals(0, controller.currentState().facesDetected)
        assertNull(controller.currentState().topBox)
        assertNull(controller.currentState().topConfidence)

        // Error -> topBox cleared & error count incremented
        returnFaces = 1
        shouldThrow = true
        nowNs += 10_000_000L
        controller.analyzeCloseable(sid1, TrackedCloseableFrame()) { sampleRawFrame(rotationDegrees = 0) }
        assertNull(controller.currentState().topBox)
        assertEquals(1L, controller.currentState().metrics.errorCount)

        // Simulate device rotation stop -> resume cleanly with new session & rotated upright dimensions
        shouldThrow = false
        controller.stopCapture(byUser = false)
        assertEquals(CaptureStatus.STOPPED, controller.currentState().status)
        assertNull(controller.currentState().topBox)

        val tokRot = requireNotNull(controller.onConfigurationRotationResume(hasCameraPermission = true))
        val sidRot = requireNotNull(controller.activateCameraSession(tokRot))
        assertEquals(0L, controller.currentState().acceptedFrames)
        assertEquals(0L, controller.currentState().metrics.errorCount)

        // Old session frame after rotation must be ignored
        val staleAfterRot = controller.analyzeCloseable(sid1, TrackedCloseableFrame()) {
            sampleRawFrame(rotationDegrees = 0)
        }
        assertTrue(staleAfterRot is FrameExecutionOutcome.IgnoredStale)

        // New rotated frame succeeds
        nowNs += 10_000_000L
        val rotOutcome = controller.analyzeCloseable(sidRot, TrackedCloseableFrame()) {
            sampleRawFrame(rotationDegrees = 90)
        }
        assertTrue(rotOutcome is FrameExecutionOutcome.Accepted)
        assertEquals(1, controller.currentState().facesDetected)
        assertEquals(2, controller.currentState().uprightWidth)
        assertEquals(4, controller.currentState().uprightHeight)

        // Stop clears box
        controller.stopCapture(byUser = true)
        assertEquals(CaptureStatus.STOPPED, controller.currentState().status)
        assertEquals(0, controller.currentState().facesDetected)
        assertNull(controller.currentState().topBox)
        assertNull(controller.currentState().topConfidence)
    }

    private fun sampleRawFrame(rotationDegrees: Int = 0): RawCameraFrame {
        val y = ByteBuffer.allocateDirect(8)
        val u = ByteBuffer.allocateDirect(2)
        val v = ByteBuffer.allocateDirect(2)
        return RawCameraFrame(
            width = 4,
            height = 2,
            format = VultusFrameAdapter.YUV_420_888_FORMAT,
            rotationDegrees = rotationDegrees,
            timestampNs = 123L,
            yPlane = RawPlane(y, 4, 1),
            uPlane = RawPlane(u, 2, 1),
            vPlane = RawPlane(v, 2, 1),
        )
    }
}
