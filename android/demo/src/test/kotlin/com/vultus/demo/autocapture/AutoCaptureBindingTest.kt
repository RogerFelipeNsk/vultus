package com.vultus.demo.autocapture

import com.vultus.demo.CaptureSessionController
import com.vultus.demo.CaptureStatus
import com.vultus.demo.FrameExecutionOutcome
import com.vultus.demo.PreprocessedFrameOutcome
import com.vultus.demo.RawCameraFrame
import com.vultus.demo.RawPlane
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
import org.junit.Assert.assertTrue
import org.junit.Test
import java.nio.ByteBuffer
import java.util.concurrent.atomic.AtomicInteger

/** R1: camera bind ordering versus the native session; R2: UI shows only the current state. */
class AutoCaptureBindingTest {
    private val config = AutoCaptureConfig(maxAttempts = 2, sessionTimeoutMs = 1_000L, minQualityScore = 0.3f)

    private class Backend : AutoCaptureBackend {
        val calls = AtomicInteger(0)
        val closes = AtomicInteger(0)
        val replies = ArrayDeque<CaptureUpdate>()
        private fun next(): CaptureUpdate {
            calls.incrementAndGet()
            return replies.removeFirstOrNull() ?: CaptureUpdate(emptyList(), null)
        }
        override fun observe(observation: CaptureObservation, nowNs: Long) = next()
        override fun advanceTime(nowNs: Long) = next()
        override fun completeProcessing(selection: SelectionToken, nowNs: Long) = next()
        override fun recordProcessingFailure(selection: SelectionToken, nowNs: Long) = next()
        override fun close() {
            closes.incrementAndGet()
        }
    }

    private class Frame : AutoCloseable {
        val closes = AtomicInteger(0)
        override fun close() {
            closes.incrementAndGet()
        }
    }

    private fun raw() = RawCameraFrame(
        width = 4,
        height = 4,
        format = VultusFrameAdapter.YUV_420_888_FORMAT,
        rotationDegrees = 0,
        timestampNs = 1L,
        yPlane = RawPlane(ByteBuffer.allocateDirect(16), 4, 1),
        uPlane = RawPlane(ByteBuffer.allocateDirect(4), 2, 1),
        vPlane = RawPlane(ByteBuffer.allocateDirect(4), 2, 1),
    )

    private fun controller() = CaptureSessionController(
        adapter = VultusFrameAdapter(preprocessor = { d, _, _, _ ->
            FrameAnalysisResult(d.width, d.height, 1, 1L, 1, 1f, 1f, 2f, 2f, 0.9f, null, 0L)
        }),
        uiThrottleNs = 0L,
    )

    private class Rig(val controller: CaptureSessionController, factory: AutoCaptureBackendFactory) {
        var now = 1L
        val opened = mutableListOf<Backend>()
        val coordinator = AutoCaptureCoordinator(
            config = AutoCaptureConfig(2, 1_000L, 0.3f),
            backendFactory = { c, t -> factory.open(c, t).also { if (it is Backend) opened += it } },
            monotonicClockNs = { now++ },
        )
        val guard = CameraBindGuard(controller, coordinator)
        val binds = AtomicInteger(0)
        val hookCalls = AtomicInteger(0)

        fun analyze(sessionId: Long): FrameExecutionOutcome {
            val frame = Frame()
            val outcome = controller.analyzeCloseable(sessionId, frame, { r: RawCameraFrame, o: PreprocessedFrameOutcome ->
                hookCalls.incrementAndGet()
                coordinator.onAnalyzed(sessionId, r, o)
            }) { RawCameraFrame(4, 4, VultusFrameAdapter.YUV_420_888_FORMAT, 0, 1L, RawPlane(ByteBuffer.allocateDirect(16), 4, 1), RawPlane(ByteBuffer.allocateDirect(4), 2, 1), RawPlane(ByteBuffer.allocateDirect(4), 2, 1)) }
            assertEquals(1, frame.closes.get())
            return outcome
        }
    }

    @Test
    fun `failed automatic start never binds the camera and nothing resumes capture`() {
        val rig = Rig(controller()) { _, _ -> throw VultusException(2004, "VLT_INVALID_CAPTURE_STATE", "limite", null) }
        val (_, token) = rig.controller.onUserStartRequested(hasCameraPermission = true)

        val result = rig.guard.bind(token, autoCapture = true) { rig.binds.incrementAndGet() }

        assertEquals(BindResult.AutoStartFailed, result)
        assertEquals("zero binds", 0, rig.binds.get())
        assertEquals(CaptureStatus.ANALYSIS_ERROR, rig.controller.currentState().status)
        assertFalse(rig.controller.currentState().isCapturing)
        assertFalse(rig.controller.canBindCamera(token))
        assertEquals(AutoCapturePhase.ERROR, rig.coordinator.currentState().phase)
        assertEquals(FrameExecutionOutcome.IgnoredStale, rig.analyze(rig.controller.currentSessionId()))
        rig.coordinator.tick()
        assertEquals(0, rig.hookCalls.get())
        assertFalse(rig.coordinator.isActive(rig.controller.currentSessionId()))
    }

    @Test
    fun `failed bind closes the automatic session of that generation and stops analysis`() {
        val rig = Rig(controller()) { _, _ -> Backend() }
        val (_, token) = rig.controller.onUserStartRequested(hasCameraPermission = true)
        var boundSession = -1L

        val result = rig.guard.bind(token, autoCapture = true) { sid ->
            boundSession = sid
            rig.binds.incrementAndGet()
            error("bindToLifecycle failed")
        }

        assertEquals(BindResult.BindFailed, result)
        assertEquals(1, rig.binds.get())
        val backend = rig.opened.single()
        assertEquals("native session closed once", 1, backend.closes.get())
        assertFalse("zero active automatic sessions", rig.coordinator.isActive(boundSession))
        assertEquals(AutoCapturePhase.ERROR, rig.coordinator.currentState().phase)
        assertEquals(CaptureStatus.ANALYSIS_ERROR, rig.controller.currentState().status)
        assertFalse(rig.controller.currentState().isCapturing)

        // A late frame or tick of that generation reaches neither the hook nor the native session.
        assertEquals(FrameExecutionOutcome.IgnoredStale, rig.analyze(boundSession))
        rig.coordinator.tick()
        rig.coordinator.onAnalyzed(boundSession, raw(), PreprocessedFrameOutcome(
            FrameAnalysisResult(4, 4, 1, 1L, 0, 0f, 0f, 0f, 0f, 0f, null, 0L), 1L,
        ))
        assertEquals(0, rig.hookCalls.get())
        assertEquals(0, backend.calls.get())

        // Only an explicit new start captures again, with a new native session.
        val (_, token2) = rig.controller.onUserStartRequested(hasCameraPermission = true)
        val ok = rig.guard.bind(token2, autoCapture = true) { rig.binds.incrementAndGet() }
        assertTrue(ok is BindResult.Bound)
        assertEquals(2, rig.opened.size)
        assertTrue(rig.coordinator.isActive((ok as BindResult.Bound).sessionId))
    }

    @Test
    fun `stale bind after stop opens no session and binds nothing, detection mode binds without a session`() {
        val rig = Rig(controller()) { _, _ -> Backend() }
        val (_, token) = rig.controller.onUserStartRequested(hasCameraPermission = true)
        rig.controller.stopCapture(byUser = true)
        assertEquals(BindResult.Stale, rig.guard.bind(token, autoCapture = true) { rig.binds.incrementAndGet() })
        assertEquals(0, rig.binds.get())
        assertTrue(rig.opened.isEmpty())

        val (_, token2) = rig.controller.onUserStartRequested(hasCameraPermission = true)
        assertTrue(rig.guard.bind(token2, autoCapture = false) { rig.binds.incrementAndGet() } is BindResult.Bound)
        assertEquals(1, rig.binds.get())
        assertTrue("continuous detection opens no native session", rig.opened.isEmpty())
    }

    // ---- R2 ----

    private class ManualMainThread {
        val queue = ArrayDeque<Runnable>()
        fun post(task: Runnable) {
            queue.addLast(task)
        }
        fun drain() {
            while (queue.isNotEmpty()) queue.removeFirst().run()
        }
    }

    private fun guiding() = CaptureUpdate(
        listOf(
            CaptureEvent.IssuesUpdated(listOf(CaptureIssue.FACE_OUT_OF_FRAME), 0L),
            CaptureEvent.StateChanged(CaptureState.Idle, CaptureState.Guiding(listOf(CaptureIssue.FACE_OUT_OF_FRAME)), 0L),
        ),
        null,
    )

    private fun timedOut() = CaptureUpdate(
        listOf(
            CaptureEvent.StateChanged(CaptureState.Idle, CaptureState.TimedOut, 0L),
            CaptureEvent.SessionEnded(CaptureState.TimedOut, 0L),
        ),
        null,
    )

    @Test
    fun `delayed analysis and ticker updates never overwrite a newer stop, restart or terminal state`() {
        val main = ManualMainThread()
        val rendered = mutableListOf<AutoCaptureUiState>()
        val backends = mutableListOf<Backend>()
        lateinit var coordinator: AutoCaptureCoordinator
        val publisher = LatestStatePublisher(main::post, { coordinator.currentState() }) { rendered += it }
        coordinator = AutoCaptureCoordinator(
            config = config,
            backendFactory = { _, _ -> Backend().also { backends += it } },
            onUiStateChanged = { publisher.notifyChanged() },
        )

        // Analysis thread produces guidance; the user stops before the main thread renders it.
        coordinator.start(1L)
        main.drain()
        backends.last().replies += guiding()
        coordinator.onAnalyzed(1L, raw(), PreprocessedFrameOutcome(FrameAnalysisResult(4, 4, 1, 1L, 0, 0f, 0f, 0f, 0f, 0f, null, 0L), 1L))
        coordinator.stop(StopReason.USER)
        rendered.clear()
        main.drain()
        assertEquals(listOf(AutoCapturePhase.INTERRUPTED), rendered.map { it.phase })

        // Ticker timeout queued, then an explicit restart before rendering: only the restart shows.
        coordinator.start(2L)
        backends.last().replies += timedOut()
        coordinator.tick()
        coordinator.start(3L)
        rendered.clear()
        main.drain()
        assertEquals(listOf(AutoCapturePhase.SEARCHING), rendered.map { it.phase })

        // Terminal state reached; a late update from the old generation cannot replace it.
        backends.last().replies += timedOut()
        coordinator.tick()
        coordinator.onAnalyzed(2L, raw(), PreprocessedFrameOutcome(FrameAnalysisResult(4, 4, 1, 1L, 0, 0f, 0f, 0f, 0f, 0f, null, 0L), 1L))
        coordinator.tick()
        rendered.clear()
        main.drain()
        assertEquals(listOf(AutoCapturePhase.TIMED_OUT), rendered.map { it.phase })
        main.drain()
        assertEquals("no extra render after the queue is empty", 1, rendered.size)
    }

    @Test
    fun `publisher coalesces bursts and renders again after the pending task ran`() {
        val main = ManualMainThread()
        var value = 0
        val rendered = mutableListOf<Int>()
        val publisher = LatestStatePublisher(main::post, { value }) { rendered += it }
        repeat(5) {
            value = it
            publisher.notifyChanged()
        }
        assertEquals(1, main.queue.size)
        main.drain()
        assertEquals(listOf(4), rendered)
        value = 9
        publisher.notifyChanged()
        main.drain()
        assertEquals(listOf(4, 9), rendered)
    }
}
