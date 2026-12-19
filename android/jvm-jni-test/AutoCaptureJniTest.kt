import com.vultus.demo.BlazeFaceModelRegistry
import com.vultus.demo.CaptureSessionController
import com.vultus.demo.EngineFrameAnalyzer
import com.vultus.demo.FrameExecutionOutcome
import com.vultus.demo.ModelVerifier
import com.vultus.demo.PreprocessedFrameOutcome
import com.vultus.demo.RawCameraFrame
import com.vultus.demo.RawPlane
import com.vultus.demo.RealVultusPreprocessor
import com.vultus.demo.UprightBox
import com.vultus.demo.VultusFrameAdapter
import com.vultus.demo.autocapture.AutoCaptureCoordinator
import com.vultus.demo.autocapture.AutoCapturePhase
import com.vultus.demo.autocapture.FrameIntegrityConsumer
import com.vultus.demo.autocapture.FramingHeuristic
import com.vultus.demo.autocapture.FramingHint
import com.vultus.demo.autocapture.SelectedFrameConsumer
import com.vultus.sdk.AutoCaptureConfig
import com.vultus.sdk.AutoCaptureSession
import com.vultus.sdk.CaptureEvent
import com.vultus.sdk.CaptureIssue
import com.vultus.sdk.CaptureObservation
import com.vultus.sdk.CaptureState
import com.vultus.sdk.CaptureUpdate
import com.vultus.sdk.QualityAssessment
import com.vultus.sdk.SelectionToken
import com.vultus.sdk.VultusException
import java.awt.Color
import java.awt.image.BufferedImage
import java.io.File
import java.nio.ByteBuffer
import java.util.concurrent.CountDownLatch
import java.util.concurrent.Executors
import java.util.concurrent.TimeUnit
import java.util.concurrent.atomic.AtomicInteger
import javax.imageio.ImageIO

private fun check(cond: Boolean, msg: String) {
    if (!cond) throw AssertionError("FAILED: $msg")
}

private const val INVALID_CAPTURE_STATE = 2004
private const val INVALID_SIGNAL_VALUE = 3001

private fun expectCode(code: Int, msg: String, block: () -> Unit) {
    try {
        block()
    } catch (e: VultusException) {
        check(e.numericCode == code, "$msg: expected $code, got ${e.numericCode} (${e.message})")
        return
    }
    throw AssertionError("FAILED: $msg: expected VultusException $code")
}

private fun cfg(attempts: Int = 3, timeoutMs: Long = 10_000L, min: Float = 0.3f) =
    AutoCaptureConfig(maxAttempts = attempts, sessionTimeoutMs = timeoutMs, minQualityScore = min)

private fun face(score: Float, vararg issues: CaptureIssue) =
    CaptureObservation.SingleFace(QualityAssessment(score, issues.toList()))

private fun ended(update: CaptureUpdate) = update.events.count { it is CaptureEvent.SessionEnded }

private fun baseline(): Pair<Long, Long> = AutoCaptureSession.liveNativeCounts().let { it[0] to it[1] }

fun main() {
    val (baseSessions, baseTokens) = baseline()
    sdkSequenceSelectsOnceAtTheCutoff()
    sdkStaleForeignAndRepeatedTokens()
    sdkFailureExhaustionAndTimeouts()
    sdkFeedbackCleanupAndInvalidValues()
    sdkClosedHandlesAndCloseRace()
    check(baseline() == baseSessions to baseTokens, "native registries must return to baseline: ${baseline()}")
    val positive = demoAdapterPathWithRealBlazeFace()
    check(baseline() == baseSessions to baseTokens, "native registries must return to baseline after demo: ${baseline()}")
    println("AUTO_CAPTURE_JNI_OK $positive liveSessions=${baseline().first} liveTokens=${baseline().second}")
}

private fun sdkSequenceSelectsOnceAtTheCutoff() {
    AutoCaptureSession.create(cfg(), 0L).use { s ->
        val noFace = s.observe(CaptureObservation.NoFace, 1L)
        check(noFace.selection == null, "no face never selects")
        check(
            noFace.events == listOf(
                CaptureEvent.IssuesUpdated(listOf(CaptureIssue.FACE_OUT_OF_FRAME), 1L),
                CaptureEvent.StateChanged(CaptureState.Idle, CaptureState.Guiding(listOf(CaptureIssue.FACE_OUT_OF_FRAME)), 1L),
            ),
            "ordered events for absence: ${noFace.events}",
        )
        val multiple = s.observe(CaptureObservation.MultipleFaces, 2L)
        check(multiple.selection == null && multiple.events.first() == CaptureEvent.IssuesUpdated(listOf(CaptureIssue.MULTIPLE_FACES), 2L), "multiple faces guidance")
        val misaligned = s.observe(face(0.99f, CaptureIssue.FACE_OUT_OF_FRAME), 3L)
        check(misaligned.selection == null, "high score with framing issue is blocked")
        val below = s.observe(face(Math.nextDown(0.3f)), 4L)
        check(below.selection == null, "score just below the cut-off is blocked")
        check(below.events.first() == CaptureEvent.IssuesUpdated(listOf(CaptureIssue.QUALITY_BELOW_THRESHOLD), 4L), "actionable reason below threshold")
        check(s.snapshot().attemptsUsed == 0, "guidance is not an attempt")

        val valid = s.observe(face(0.3f), 5L)
        val token = valid.selection ?: throw AssertionError("FAILED: score equal to the cut-off must select")
        check(valid.events == listOf(
            CaptureEvent.IssuesUpdated(emptyList(), 5L),
            CaptureEvent.StateChanged(CaptureState.Guiding(listOf(CaptureIssue.QUALITY_BELOW_THRESHOLD)), CaptureState.Ready, 5L),
        ), "selection clears feedback and moves to Ready: ${valid.events}")
        check(token.toString() == "SelectionToken(..)", "token must not expose its value")

        for (now in 5L..8L) {
            val repeat = s.observe(face(1.0f), now)
            check(repeat.selection == null && repeat.events.isEmpty(), "repeated frames do not select again")
        }
        check(s.snapshot().state == CaptureState.Ready, "pending selection keeps Ready")

        val done = s.completeProcessing(token, 9L)
        check(done.events == listOf(
            CaptureEvent.AttemptRecorded(1, 3, true, 9L),
            CaptureEvent.StateChanged(CaptureState.Ready, CaptureState.Captured, 9L),
            CaptureEvent.SessionEnded(CaptureState.Captured, 9L),
        ), "completion events: ${done.events}")
        expectCode(INVALID_CAPTURE_STATE, "repeated completion") { s.completeProcessing(token, 10L) }
        expectCode(INVALID_CAPTURE_STATE, "observe after terminal") { s.observe(face(1.0f), 11L) }
        check(s.snapshot().state == CaptureState.Captured && s.snapshot().attemptsUsed == 1, "Captured once")
    }
}

private fun sdkStaleForeignAndRepeatedTokens() {
    AutoCaptureSession.create(cfg(), 0L).use { a ->
        AutoCaptureSession.create(cfg(), 0L).use { b ->
            val tokenA = a.observe(face(0.9f), 1L).selection!!
            a.recordProcessingFailure(tokenA, 2L)
            val tokenB = a.observe(face(0.9f), 3L).selection!!
            check(tokenA != tokenB, "each selection gets its own token")
            expectCode(INVALID_CAPTURE_STATE, "late success of A after B") { a.completeProcessing(tokenA, 4L) }
            expectCode(INVALID_CAPTURE_STATE, "late failure of A after B") { a.recordProcessingFailure(tokenA, 5L) }
            expectCode(INVALID_CAPTURE_STATE, "repeated late A") { a.completeProcessing(tokenA, 6L) }
            check(a.snapshot().attemptsUsed == 1 && a.snapshot().state == CaptureState.Ready, "B stays pending after stale A")

            val foreign = b.observe(face(0.9f), 1L).selection!!
            expectCode(INVALID_CAPTURE_STATE, "token from another session") { a.completeProcessing(foreign, 7L) }
            expectCode(INVALID_CAPTURE_STATE, "A's token in session B") { b.completeProcessing(tokenB, 2L) }
            check(b.snapshot().attemptsUsed == 0 && b.snapshot().state == CaptureState.Ready, "B untouched by foreign token")

            a.completeProcessing(tokenB, 8L)
            check(a.snapshot().state == CaptureState.Captured && a.snapshot().attemptsUsed == 2, "B completes with its own token")
            b.close()
            expectCode(INVALID_CAPTURE_STATE, "token of a closed session") { a.recordProcessingFailure(foreign, 9L) }
        }
    }
}

private fun sdkFailureExhaustionAndTimeouts() {
    AutoCaptureSession.create(cfg(attempts = 2), 0L).use { s ->
        s.recordProcessingFailure(s.observe(face(0.9f), 1L).selection!!, 2L)
        val last = s.recordProcessingFailure(s.observe(face(0.9f), 3L).selection!!, 4L, listOf(CaptureIssue.QUALITY_BELOW_THRESHOLD))
        check(last.events.last() == CaptureEvent.SessionEnded(CaptureState.AttemptsExhausted, 4L), "last failed attempt exhausts")
        check(s.snapshot().attemptsUsed == 2, "two attempts used")
    }
    val deadline = 1_000_000L
    AutoCaptureSession.create(cfg(timeoutMs = 1L), 0L).use { s ->
        check(s.advanceTime(deadline - 1).events.isEmpty(), "before deadline nothing ends")
        val t = s.advanceTime(deadline)
        check(t.events == listOf(
            CaptureEvent.StateChanged(CaptureState.Idle, CaptureState.TimedOut, deadline),
            CaptureEvent.SessionEnded(CaptureState.TimedOut, deadline),
        ), "timeout without frames at the exact deadline")
        check(s.advanceTime(deadline + 10).events.isEmpty(), "SessionEnded emitted once")
    }
    AutoCaptureSession.create(cfg(timeoutMs = 1L), 0L).use { s ->
        val atDeadline = s.observe(face(1.0f), deadline)
        check(atDeadline.selection == null && ended(atDeadline) == 1, "good frame at the exact deadline times out")
    }
    for (failure in listOf(false, true)) {
        AutoCaptureSession.create(cfg(timeoutMs = 1L), 0L).use { s ->
            val token = s.observe(face(0.9f), 10L).selection!!
            val late = if (failure) s.recordProcessingFailure(token, deadline) else s.completeProcessing(token, deadline)
            check(late.events.last() == CaptureEvent.SessionEnded(CaptureState.TimedOut, deadline) && ended(late) == 1, "timeout during processing (failure=$failure)")
            expectCode(INVALID_CAPTURE_STATE, "token after timeout (failure=$failure)") { s.completeProcessing(token, deadline + 1) }
            expectCode(INVALID_CAPTURE_STATE, "failure after timeout (failure=$failure)") { s.recordProcessingFailure(token, deadline + 2) }
            check(s.snapshot().attemptsUsed == 0 && s.snapshot().state == CaptureState.TimedOut, "timeout consumes no attempt")
        }
    }
}

private fun sdkFeedbackCleanupAndInvalidValues() {
    AutoCaptureSession.create(cfg(min = 0.8f), 0L).use { s ->
        s.observe(face(0.1f), 1L)
        val absent = s.observe(CaptureObservation.NoFace, 2L)
        check(absent.events == listOf(
            CaptureEvent.IssuesUpdated(listOf(CaptureIssue.FACE_OUT_OF_FRAME), 2L),
            CaptureEvent.StateChanged(
                CaptureState.Guiding(listOf(CaptureIssue.QUALITY_BELOW_THRESHOLD)),
                CaptureState.Guiding(listOf(CaptureIssue.FACE_OUT_OF_FRAME)),
                2L,
            ),
        ), "low quality -> absence replaces the reason: ${absent.events}")

        val before = s.snapshot()
        expectCode(INVALID_SIGNAL_VALUE, "NaN score") { s.observe(face(Float.NaN), 3L) }
        expectCode(INVALID_SIGNAL_VALUE, "score above 1") { s.observe(face(1.5f), 3L) }
        expectCode(INVALID_CAPTURE_STATE, "clock regression") { s.observe(CaptureObservation.NoFace, 1L) }
        expectCode(INVALID_CAPTURE_STATE, "negative timestamp") { s.advanceTime(-1L) }
        check(s.snapshot() == before, "invalid input does not mutate the session")
    }
    expectCode(INVALID_CAPTURE_STATE, "zero attempts") { AutoCaptureSession.create(cfg(attempts = 0), 0L) }
    expectCode(INVALID_CAPTURE_STATE, "zero timeout") { AutoCaptureSession.create(cfg(timeoutMs = 0L), 0L) }
    expectCode(INVALID_SIGNAL_VALUE, "cut-off above 1") { AutoCaptureSession.create(cfg(min = 1.1f), 0L) }
}

private fun sdkClosedHandlesAndCloseRace() {
    val s = AutoCaptureSession.create(cfg(), 0L)
    val token = s.observe(face(0.9f), 1L).selection!!
    s.close()
    s.close()
    expectCode(INVALID_CAPTURE_STATE, "observe after close") { s.observe(CaptureObservation.NoFace, 2L) }
    expectCode(INVALID_CAPTURE_STATE, "complete after close") { s.completeProcessing(token, 2L) }
    expectCode(INVALID_CAPTURE_STATE, "snapshot after close") { s.snapshot() }

    // Concurrent observe/complete vs close: only typed errors, no crash, no leaked tokens.
    val pool = Executors.newFixedThreadPool(4)
    try {
        repeat(30) {
            val session = AutoCaptureSession.create(cfg(attempts = 1_000), 0L)
            val start = CountDownLatch(1)
            val unexpected = AtomicInteger(0)
            val futures = (0 until 3).map { worker ->
                pool.submit {
                    start.await()
                    for (step in 0 until 300) {
                        try {
                            val now = System.nanoTime()
                            val sel = session.observe(face(0.9f), now)
                            sel.selection?.let { session.recordProcessingFailure(it, System.nanoTime()) }
                        } catch (e: VultusException) {
                            if (e.numericCode != INVALID_CAPTURE_STATE) unexpected.incrementAndGet()
                        } catch (_: Throwable) {
                            unexpected.incrementAndGet()
                        }
                    }
                    worker
                }
            }
            start.countDown()
            Thread.sleep(1)
            session.close()
            futures.forEach { it.get(30, TimeUnit.SECONDS) }
            check(unexpected.get() == 0, "only VLT_INVALID_CAPTURE_STATE may surface during close race")
        }
    } finally {
        pool.shutdownNow()
    }
}

// ---- Demo adapter path with real BlazeFace and external licensed fixtures ----

private class TrackedCloseable : AutoCloseable {
    val closes = AtomicInteger(0)
    override fun close() {
        closes.incrementAndGet()
    }
}

private class YuvFrame(val width: Int, val height: Int, val y: ByteArray, val u: ByteArray, val v: ByteArray) {
    fun raw(timestampNs: Long): RawCameraFrame = RawCameraFrame(
        width = width,
        height = height,
        format = VultusFrameAdapter.YUV_420_888_FORMAT,
        rotationDegrees = 0,
        timestampNs = timestampNs,
        yPlane = RawPlane(direct(y), width, 1),
        uPlane = RawPlane(direct(u), width / 2, 1),
        vPlane = RawPlane(direct(v), width / 2, 1),
    )

    private fun direct(bytes: ByteArray) = ByteBuffer.allocateDirect(bytes.size).apply { put(bytes); flip() }
}

private fun toYuv(img: BufferedImage): YuvFrame {
    val w = img.width
    val h = img.height
    val y = ByteArray(w * h)
    val u = ByteArray((w / 2) * (h / 2))
    val v = ByteArray((w / 2) * (h / 2))
    for (row in 0 until h) {
        for (col in 0 until w) {
            val rgb = img.getRGB(col, row)
            val r = ((rgb ushr 16) and 0xFF).toDouble()
            val g = ((rgb ushr 8) and 0xFF).toDouble()
            val b = (rgb and 0xFF).toDouble()
            y[row * w + col] = (0.299 * r + 0.587 * g + 0.114 * b).toInt().coerceIn(0, 255).toByte()
            if (row % 2 == 0 && col % 2 == 0) {
                val idx = (row / 2) * (w / 2) + (col / 2)
                u[idx] = (-0.168736 * r - 0.331264 * g + 0.5 * b + 128.0).toInt().coerceIn(0, 255).toByte()
                v[idx] = (0.5 * r - 0.418688 * g - 0.081312 * b + 128.0).toInt().coerceIn(0, 255).toByte()
            }
        }
    }
    return YuvFrame(w, h, y, u, v)
}

private fun canvas(w: Int, h: Int, draw: (java.awt.Graphics2D) -> Unit): BufferedImage {
    val img = BufferedImage(w, h, BufferedImage.TYPE_INT_RGB)
    val g = img.createGraphics()
    g.color = Color(128, 128, 128)
    g.fillRect(0, 0, w, h)
    draw(g)
    g.dispose()
    return img
}

private fun even(x: Double): Int = (Math.round(x / 2.0) * 2).toInt()

private fun demoAdapterPathWithRealBlazeFace(): String {
    val bfFile = File("models/cache/blazeface-short-range-onnx/${BlazeFaceModelRegistry.FILE_NAME}")
    val idA = File("bench/fixtures/faces/id01_a.jpg")
    val idB = File("bench/fixtures/faces/id02_a.jpg")
    check(bfFile.isFile && idA.isFile && idB.isFile, "BlazeFace model and licensed fixtures must exist outside the APK (run `cargo xtask fetch-fixtures`)")
    val faceA = ImageIO.read(idA)
    val faceB = ImageIO.read(idB)

    return ModelVerifier.loadValidatedDetector(bfFile).use { engine ->
        val adapter = VultusFrameAdapter(EngineFrameAnalyzer(engine))
        // Locate the fixture face once with the real detector to compose geometric scenes.
        val probe = adapter.process(toYuv(canvas(even(faceA.width.toDouble()), even(faceA.height.toDouble())) { it.drawImage(faceA, 0, 0, null) }).raw(1L)).analysis
        check(probe.facesDetected == 1, "fixture must contain one detectable face")
        val fcx = probe.topBoxX + probe.topBoxW / 2.0
        val fcy = probe.topBoxY + probe.topBoxH / 2.0

        // Valid scene: face centred, width ratio 0.45 (inside the demo range [0.25, 0.70]).
        val cw = even(probe.topBoxW / 0.45)
        val ch = even(cw * 1.25)
        val centred = toYuv(canvas(cw, ch) { it.drawImage(faceA, (cw / 2.0 - fcx).toInt(), (ch / 2.0 - fcy).toInt(), null) })
        // Misaligned scene: same face shifted to the right third.
        val shifted = toYuv(canvas(cw, ch) { it.drawImage(faceA, (cw * 0.80 - fcx).toInt(), (ch / 2.0 - fcy).toInt(), null) })
        // Two different licensed faces side by side.
        val pw = even(faceA.width + faceB.width * (faceA.height.toDouble() / faceB.height))
        val pair = toYuv(canvas(pw, even(faceA.height.toDouble())) {
            it.drawImage(faceA, 0, 0, null)
            it.drawImage(faceB, faceA.width, 0, (faceB.width * (faceA.height.toDouble() / faceB.height)).toInt(), faceA.height, null)
        })
        val empty = toYuv(canvas(cw, ch) {})

        val heuristic = FramingHeuristic()
        val consumerCalls = AtomicInteger(0)
        var openDuringConsume = -1
        var currentFrame: TrackedCloseable? = null
        val integrity = FrameIntegrityConsumer(RealVultusPreprocessor)
        var integrityResult = false
        val consumer = SelectedFrameConsumer { frame, outcome ->
            consumerCalls.incrementAndGet()
            openDuringConsume = currentFrame!!.closes.get()
            integrityResult = integrity.consume(frame, outcome)
            integrityResult
        }
        val terminals = AtomicInteger(0)
        val coordinator = AutoCaptureCoordinator(
            config = AutoCaptureConfig(maxAttempts = 3, sessionTimeoutMs = 60_000L, minQualityScore = 0.30f),
            heuristic = heuristic,
            consumer = consumer,
            onTerminal = { _, _ -> terminals.incrementAndGet() },
        )
        val controller = CaptureSessionController(adapter = adapter, uiThrottleNs = 0L, modelReady = true, isDetectorMode = true)
        val (_, tok) = controller.onUserStartRequested(hasCameraPermission = true)
        val sid = controller.activateCameraSession(tok) ?: throw AssertionError("FAILED: session must activate")
        coordinator.start(sid)

        val trace = mutableListOf<String>()
        fun feed(label: String, scene: YuvFrame, ts: Long): AutoCapturePhase {
            val tracked = TrackedCloseable()
            currentFrame = tracked
            val outcome = controller.analyzeCloseable(sid, tracked, { raw, out -> coordinator.onAnalyzed(sid, raw, out) }) { scene.raw(ts) }
            check(outcome is FrameExecutionOutcome.Accepted, "$label frame must be analyzed")
            check(tracked.closes.get() == 1, "$label frame closed exactly once")
            val st = coordinator.currentState()
            trace += "$label:${st.phase}:${st.issues.joinToString("+") { it.guidanceCode }}"
            return st.phase
        }

        check(feed("empty", empty, 10L) == AutoCapturePhase.GUIDING, "empty scene guides")
        check(coordinator.currentState().issues == listOf(CaptureIssue.FACE_OUT_OF_FRAME), "absence -> FACE_OUT_OF_FRAME")

        feed("pair", pair, 20L)
        check(coordinator.currentState().issues == listOf(CaptureIssue.MULTIPLE_FACES), "two real faces -> MULTIPLE_FACES: $trace")

        feed("shifted", shifted, 30L)
        check(coordinator.currentState().issues.contains(CaptureIssue.FACE_OUT_OF_FRAME), "shifted real face -> FACE_OUT_OF_FRAME: $trace")
        check(FramingHint.CENTER_FACE in coordinator.currentState().hints, "shifted face hints to centre")
        check(consumerCalls.get() == 0, "no selection before a valid framing")

        check(feed("centred", centred, 40L) == AutoCapturePhase.CAPTURED, "centred real face is selected and completed: $trace")
        check(consumerCalls.get() == 1, "exactly one delivery")
        check(openDuringConsume == 0, "consumer ran before the frame was closed")
        check(integrityResult, "consumer verified the selected buffer matches the analyzed frame")
        check(coordinator.currentState().attemptsUsed == 1, "one attempt consumed by completion")

        repeat(3) { feed("repeat$it", centred, 50L + it) }
        check(consumerCalls.get() == 1, "repeated frames after capture never deliver again")
        check(terminals.get() == 1, "terminal reported once")

        // Detection results through the same path stay identical with the hook attached.
        val plain = adapter.process(centred.raw(60L)).analysis
        val box = UprightBox(plain.topBoxX, plain.topBoxY, plain.topBoxW, plain.topBoxH)
        val framing = heuristic.evaluate(plain.facesDetected, box, plain.uprightWidth, plain.uprightHeight)
        check(framing.observation is CaptureObservation.SingleFace, "centred scene yields a single-face observation")

        coordinator.release()
        controller.stopCapture(byUser = true)
        trace.joinToString(" ")
    }
}
