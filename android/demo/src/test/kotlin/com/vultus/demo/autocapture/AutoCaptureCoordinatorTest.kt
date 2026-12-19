package com.vultus.demo.autocapture

import com.vultus.demo.CaptureSessionController
import com.vultus.demo.FrameExecutionOutcome
import com.vultus.demo.PreprocessedFrameOutcome
import com.vultus.demo.RawCameraFrame
import com.vultus.demo.RawPlane
import com.vultus.demo.StartAction
import com.vultus.demo.VultusFrameAdapter
import com.vultus.sdk.AutoCaptureConfig
import com.vultus.sdk.CaptureEvent
import com.vultus.sdk.CaptureIssue
import com.vultus.sdk.CaptureObservation
import com.vultus.sdk.CaptureState
import com.vultus.sdk.CaptureUpdate
import com.vultus.sdk.FrameAnalysisResult
import com.vultus.sdk.SelectionToken
import com.vultus.sdk.VultusException
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertSame
import org.junit.Assert.assertTrue
import org.junit.Test
import java.nio.ByteBuffer
import java.util.concurrent.atomic.AtomicInteger

/**
 * Lifecycle tests for the demo wiring. The backend only replays scripted native replies and
 * records calls; capture rules are proven against the real Rust session in
 * `android/jvm-jni-test/AutoCaptureJniTest.kt`.
 */
class AutoCaptureCoordinatorTest {
    private val config = AutoCaptureConfig(maxAttempts = 2, sessionTimeoutMs = 1_000L, minQualityScore = 0.3f)

    private fun token(value: Long): SelectionToken =
        SelectionToken::class.java.getDeclaredConstructor(Long::class.javaPrimitiveType)
            .apply { isAccessible = true }
            .newInstance(value)

    private class Call(val kind: String, val observation: CaptureObservation?, val token: SelectionToken?, val nowNs: Long)

    private class ScriptedBackend : AutoCaptureBackend {
        val calls = mutableListOf<Call>()
        val replies = ArrayDeque<() -> CaptureUpdate>()
        val closes = AtomicInteger(0)

        private fun reply(): CaptureUpdate = replies.removeFirstOrNull()?.invoke() ?: CaptureUpdate(emptyList(), null)

        override fun observe(observation: CaptureObservation, nowNs: Long): CaptureUpdate {
            calls += Call("observe", observation, null, nowNs)
            return reply()
        }

        override fun advanceTime(nowNs: Long): CaptureUpdate {
            calls += Call("advance", null, null, nowNs)
            return reply()
        }

        override fun completeProcessing(selection: SelectionToken, nowNs: Long): CaptureUpdate {
            calls += Call("complete", null, selection, nowNs)
            return reply()
        }

        override fun recordProcessingFailure(selection: SelectionToken, nowNs: Long): CaptureUpdate {
            calls += Call("failure", null, selection, nowNs)
            return reply()
        }

        override fun close() {
            closes.incrementAndGet()
        }
    }

    private class Harness(
        consumer: SelectedFrameConsumer = SelectedFrameConsumer { _, _ -> true },
    ) {
        var now = 10L
        val backends = mutableListOf<ScriptedBackend>()
        val terminals = mutableListOf<Pair<Long, AutoCapturePhase>>()
        val coordinator = AutoCaptureCoordinator(
            config = AutoCaptureConfig(2, 1_000L, 0.3f),
            consumer = consumer,
            backendFactory = { _, _ -> ScriptedBackend().also { backends += it } },
            monotonicClockNs = { now++ },
            onTerminal = { generation, state -> terminals += generation to state.phase },
        )
        val backend: ScriptedBackend get() = backends.last()
    }

    private class TrackedFrame : AutoCloseable {
        val closes = AtomicInteger(0)
        override fun close() {
            closes.incrementAndGet()
        }
    }

    private fun rawFrame(): RawCameraFrame {
        val y = ByteBuffer.allocateDirect(16)
        val uv = ByteBuffer.allocateDirect(4)
        return RawCameraFrame(
            width = 4,
            height = 4,
            format = VultusFrameAdapter.YUV_420_888_FORMAT,
            rotationDegrees = 0,
            timestampNs = 5L,
            yPlane = RawPlane(y, 4, 1),
            uPlane = RawPlane(uv, 2, 1),
            vPlane = RawPlane(uv.duplicate(), 2, 1),
        )
    }

    private fun analysis(faces: Int, box: FloatArray = floatArrayOf(0f, 0f, 0f, 0f), confidence: Float = 0f, w: Int = 100, h: Int = 100) =
        FrameAnalysisResult(
            uprightWidth = w,
            uprightHeight = h,
            tensorLen = 1,
            tensorDigestFnv1a = 7L,
            facesDetected = faces,
            topBoxX = box[0],
            topBoxY = box[1],
            topBoxW = box[2],
            topBoxH = box[3],
            topConfidence = confidence,
            embedding = null,
            embeddingDigestFnv1a = 0L,
        )

    private fun outcome(faces: Int, box: FloatArray = floatArrayOf(0f, 0f, 0f, 0f), confidence: Float = 0f, w: Int = 100, h: Int = 100) =
        PreprocessedFrameOutcome(analysis(faces, box, confidence, w, h), latencyNs = 1L)

    private val centeredBox = floatArrayOf(30f, 30f, 40f, 40f)

    private fun guiding(issues: List<CaptureIssue>, from: CaptureState = CaptureState.Idle): () -> CaptureUpdate = {
        CaptureUpdate(
            listOf(CaptureEvent.IssuesUpdated(issues, 0L), CaptureEvent.StateChanged(from, CaptureState.Guiding(issues), 0L)),
            null,
        )
    }

    private fun selected(t: SelectionToken): () -> CaptureUpdate = {
        CaptureUpdate(listOf(CaptureEvent.StateChanged(CaptureState.Idle, CaptureState.Ready, 0L)), t)
    }

    private fun captured(): () -> CaptureUpdate = {
        CaptureUpdate(
            listOf(
                CaptureEvent.AttemptRecorded(1, 2, true, 0L),
                CaptureEvent.StateChanged(CaptureState.Ready, CaptureState.Captured, 0L),
                CaptureEvent.SessionEnded(CaptureState.Captured, 0L),
            ),
            null,
        )
    }

    @Test
    fun `heuristic output reaches the native session and detector confidence is ignored`() {
        val h = Harness()
        h.coordinator.start(1L)
        assertEquals(AutoCapturePhase.SEARCHING, h.coordinator.currentState().phase)

        h.backend.replies += guiding(listOf(CaptureIssue.FACE_OUT_OF_FRAME))
        assertFalse(h.coordinator.onAnalyzed(1L, rawFrame(), outcome(0)))
        assertEquals(CaptureObservation.NoFace, h.backend.calls.last().observation)
        assertEquals(AutoCapturePhase.GUIDING, h.coordinator.currentState().phase)
        assertEquals(listOf(CaptureIssue.FACE_OUT_OF_FRAME), h.coordinator.currentState().issues)

        h.coordinator.onAnalyzed(1L, rawFrame(), outcome(2, centeredBox))
        assertEquals(CaptureObservation.MultipleFaces, h.backend.calls.last().observation)

        val misplaced = floatArrayOf(0f, 0f, 20f, 20f)
        h.coordinator.onAnalyzed(1L, rawFrame(), outcome(1, misplaced, confidence = 0.99f))
        val high = h.backend.calls.last().observation
        h.coordinator.onAnalyzed(1L, rawFrame(), outcome(1, misplaced, confidence = 0.01f))
        assertEquals("confidence must not change the observation", high, h.backend.calls.last().observation)
        assertTrue(CaptureIssue.FACE_OUT_OF_FRAME in (high as CaptureObservation.SingleFace).assessment.issues)

        // Timestamps come from the injected monotonic clock, strictly increasing.
        val stamps = h.backend.calls.map { it.nowNs }
        assertEquals(stamps.sorted(), stamps)
        assertEquals(stamps.size, stamps.toSet().size)
    }

    @Test
    fun `invalid assessment never observes and only advances time`() {
        val h = Harness()
        h.coordinator.start(1L)
        h.coordinator.onAnalyzed(1L, rawFrame(), outcome(1, floatArrayOf(Float.NaN, 0f, 10f, 10f)))
        assertEquals("advance", h.backend.calls.single().kind)
        assertTrue(h.coordinator.currentState().assessmentUnavailable)
    }

    @Test
    fun `selection is consumed once while the frame is open and completed with the same token`() {
        val tracked = TrackedFrame()
        var seenOpen = -1
        var consumedFrame: RawCameraFrame? = null
        val consumes = AtomicInteger(0)
        val h = Harness(consumer = { frame, _ ->
            consumes.incrementAndGet()
            seenOpen = tracked.closes.get()
            consumedFrame = frame
            true
        })
        val controller = CaptureSessionController(
            adapter = VultusFrameAdapter(preprocessor = { _, _, _, _ -> analysis(1, centeredBox) }),
            uiThrottleNs = 0L,
            isDetectorMode = true,
        )
        val (action, bindToken) = controller.onUserStartRequested(hasCameraPermission = true)
        assertEquals(StartAction.BIND_CAMERA, action)
        val sid = controller.activateCameraSession(bindToken)!!
        h.coordinator.start(sid)
        val t = token(41L)
        h.backend.replies += selected(t)
        h.backend.replies += captured()

        val frame = rawFrame()
        val result = controller.analyzeCloseable(sid, tracked, { raw, out -> h.coordinator.onAnalyzed(sid, raw, out) }) { frame }

        assertTrue(result is FrameExecutionOutcome.Accepted)
        assertEquals(1, consumes.get())
        assertEquals("consumer must run before the frame is closed", 0, seenOpen)
        assertSame(frame, consumedFrame)
        assertEquals(1, tracked.closes.get())
        assertEquals(listOf("observe", "complete"), h.backend.calls.map { it.kind })
        assertEquals(t, h.backend.calls.last().token)
        assertEquals(AutoCapturePhase.CAPTURED, h.coordinator.currentState().phase)
        assertEquals(1, h.coordinator.currentState().selectedFrames)
        assertEquals(listOf(sid to AutoCapturePhase.CAPTURED), h.terminals)
        assertEquals("terminal state releases the native session", 1, h.backend.closes.get())

        // Repeated frames after the terminal state never reach the session.
        val again = TrackedFrame()
        controller.analyzeCloseable(sid, again, { raw, out -> h.coordinator.onAnalyzed(sid, raw, out) }) { rawFrame() }
        assertEquals(2, h.backend.calls.size)
        assertEquals(1, again.closes.get())
        assertEquals(1, h.terminals.size)
    }

    @Test
    fun `consumer failure records failure with the same token and keeps the session`() {
        val h = Harness(consumer = { _, _ -> throw IllegalStateException("buffer unavailable") })
        h.coordinator.start(3L)
        val t = token(7L)
        h.backend.replies += selected(t)
        h.backend.replies += {
            CaptureUpdate(
                listOf(
                    CaptureEvent.AttemptRecorded(1, 2, false, 0L),
                    CaptureEvent.StateChanged(CaptureState.Ready, CaptureState.Detecting, 0L),
                ),
                null,
            )
        }
        assertTrue(h.coordinator.onAnalyzed(3L, rawFrame(), outcome(1, centeredBox)))
        assertEquals("failure", h.backend.calls.last().kind)
        assertEquals(t, h.backend.calls.last().token)
        assertEquals(1, h.coordinator.currentState().attemptsUsed)
        assertEquals(AutoCapturePhase.SEARCHING, h.coordinator.currentState().phase)
        assertEquals(0, h.backend.closes.get())
    }

    @Test
    fun `stale generation and native rejection of a response leave the current selection alone`() {
        val h = Harness()
        h.coordinator.start(5L)
        assertEquals(ResponseOutcome.IGNORED_STALE, h.coordinator.reportProcessingResult(4L, token(1L), true))
        assertFalse(h.coordinator.onAnalyzed(4L, rawFrame(), outcome(1, centeredBox)))
        assertEquals(0, h.backend.calls.size)

        h.backend.replies += { throw VultusException(2004, "VLT_INVALID_CAPTURE_STATE", "token obsoleto", null) }
        assertEquals(ResponseOutcome.REJECTED_BY_SESSION, h.coordinator.reportProcessingResult(5L, token(2L), true))
        assertEquals(AutoCapturePhase.SEARCHING, h.coordinator.currentState().phase)
        assertEquals(2, h.coordinator.currentState().ignoredResponses)
        assertEquals(0, h.backend.closes.get())
    }

    @Test
    fun `ticker times out without frames once and stops calling the session`() {
        val h = Harness()
        h.coordinator.tick()
        assertTrue("no session before start", h.backends.isEmpty())
        h.coordinator.start(9L)
        h.coordinator.tick()
        h.backend.replies += {
            CaptureUpdate(
                listOf(
                    CaptureEvent.StateChanged(CaptureState.Idle, CaptureState.TimedOut, 0L),
                    CaptureEvent.SessionEnded(CaptureState.TimedOut, 0L),
                ),
                null,
            )
        }
        h.coordinator.tick()
        h.coordinator.tick()
        h.coordinator.onAnalyzed(9L, rawFrame(), outcome(1, centeredBox))
        assertEquals(listOf("advance", "advance"), h.backend.calls.map { it.kind })
        assertEquals(AutoCapturePhase.TIMED_OUT, h.coordinator.currentState().phase)
        assertNull(h.coordinator.currentState().remainingMs)
        assertEquals(listOf(9L to AutoCapturePhase.TIMED_OUT), h.terminals)
        assertEquals(1, h.backend.closes.get())
    }

    @Test
    fun `stop, rotation, pause and restart close sessions idempotently and start clean`() {
        val h = Harness()
        h.coordinator.start(1L)
        h.backend.replies += guiding(listOf(CaptureIssue.MULTIPLE_FACES))
        h.coordinator.onAnalyzed(1L, rawFrame(), outcome(2))
        val first = h.backend

        h.coordinator.stop(StopReason.ROTATION)
        h.coordinator.stop(StopReason.USER)
        assertEquals(1, first.closes.get())
        assertEquals(AutoCapturePhase.INTERRUPTED, h.coordinator.currentState().phase)
        assertEquals(StopReason.ROTATION, h.coordinator.currentState().stopReason)
        assertEquals(emptyList<CaptureIssue>(), h.coordinator.currentState().issues)
        h.coordinator.onAnalyzed(1L, rawFrame(), outcome(1, centeredBox))
        h.coordinator.tick()
        assertEquals(1, first.calls.size)

        h.coordinator.start(2L)
        val second = h.backend
        assertTrue(first !== second)
        assertEquals(AutoCapturePhase.SEARCHING, h.coordinator.currentState().phase)
        assertEquals(0, h.coordinator.currentState().attemptsUsed)
        h.coordinator.start(3L)
        assertEquals("restart closes the previous session", 1, second.closes.get())
        h.coordinator.stop(StopReason.LIFECYCLE)
        h.coordinator.release()
        assertEquals(1, h.backend.closes.get())
        assertEquals(emptyList<Pair<Long, AutoCapturePhase>>(), h.terminals)
    }

    @Test
    fun `interruption by rotation can be shown after recreation without opening a session`() {
        val h = Harness()
        h.coordinator.showInterrupted(StopReason.ROTATION)
        assertEquals(AutoCapturePhase.INTERRUPTED, h.coordinator.currentState().phase)
        assertEquals(StopReason.ROTATION, h.coordinator.currentState().stopReason)
        assertTrue(h.backends.isEmpty())
        h.coordinator.start(1L)
        h.coordinator.showInterrupted(StopReason.ROTATION)
        assertEquals("ignored while a session is open", AutoCapturePhase.SEARCHING, h.coordinator.currentState().phase)
    }

    @Test
    fun `native error ends in error state and releases the session`() {
        val h = Harness()
        h.coordinator.start(1L)
        h.backend.replies += { throw VultusException(2004, "VLT_INVALID_CAPTURE_STATE", "timestamp monotônico regrediu", null) }
        h.coordinator.onAnalyzed(1L, rawFrame(), outcome(0))
        assertEquals(AutoCapturePhase.ERROR, h.coordinator.currentState().phase)
        assertEquals(1, h.backend.closes.get())
        assertEquals(listOf(1L to AutoCapturePhase.ERROR), h.terminals)
    }

    @Test
    fun `factory failure surfaces an error without a session`() {
        val coordinator = AutoCaptureCoordinator(
            config = config,
            backendFactory = { _, _ -> throw VultusException(2004, "VLT_INVALID_CAPTURE_STATE", "limite", null) },
        )
        coordinator.start(1L)
        assertEquals(AutoCapturePhase.ERROR, coordinator.currentState().phase)
        coordinator.tick()
        coordinator.stop(StopReason.USER)
        assertEquals(AutoCapturePhase.ERROR, coordinator.currentState().phase)
    }

    @Test
    fun `hook only runs for accepted frames of the active session and every path closes the frame once`() {
        var fail = false
        val controller = CaptureSessionController(
            adapter = VultusFrameAdapter(preprocessor = { _, _, _, _ ->
                if (fail) throw VultusException(1001, "VLT_INVALID_FRAME", "bad", null)
                analysis(1, centeredBox)
            }),
            uiThrottleNs = 0L,
        )
        val hookCalls = AtomicInteger(0)
        val hook: (RawCameraFrame, PreprocessedFrameOutcome) -> Unit = { _, _ -> hookCalls.incrementAndGet() }

        // Permission denied: no camera session, hook never invoked.
        val (_, permToken) = controller.onUserStartRequested(hasCameraPermission = false)
        controller.onPermissionResult(permToken, granted = false, shouldShowRationale = true)
        val denied = TrackedFrame()
        assertEquals(FrameExecutionOutcome.IgnoredStale, controller.analyzeCloseable(1L, denied, hook) { rawFrame() })
        assertEquals(1, denied.closes.get())

        val (_, tok) = controller.onUserStartRequested(hasCameraPermission = true)
        val sid = controller.activateCameraSession(tok)!!

        val ok = TrackedFrame()
        controller.analyzeCloseable(sid, ok, hook) { rawFrame() }
        assertEquals(1, ok.closes.get())

        fail = true
        val rejected = TrackedFrame()
        assertTrue(controller.analyzeCloseable(sid, rejected, hook) { rawFrame() } is FrameExecutionOutcome.Rejected)
        assertEquals(1, rejected.closes.get())
        fail = false

        val throwing = TrackedFrame()
        val outcome = controller.analyzeCloseable(sid, throwing, { _, _ -> error("hook failure") }) { rawFrame() }
        assertTrue("hook failure must not change detection", outcome is FrameExecutionOutcome.Accepted)
        assertEquals(1, throwing.closes.get())

        val extractFails = TrackedFrame()
        controller.analyzeCloseable(sid, extractFails, hook) { error("extract") }
        assertEquals(1, extractFails.closes.get())

        controller.stopCapture(byUser = true)
        val stale = TrackedFrame()
        assertEquals(FrameExecutionOutcome.IgnoredStale, controller.analyzeCloseable(sid, stale, hook) { rawFrame() })
        assertEquals(1, stale.closes.get())

        assertEquals("only the single accepted frame of the active session reaches the hook", 1, hookCalls.get())
    }
}
