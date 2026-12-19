package com.vultus.demo

import android.graphics.Bitmap
import android.graphics.BitmapFactory
import android.graphics.Canvas
import android.graphics.Color
import android.test.InstrumentationTestCase
import com.vultus.demo.autocapture.AutoCaptureCoordinator
import com.vultus.demo.autocapture.AutoCapturePhase
import com.vultus.demo.autocapture.FrameIntegrityConsumer
import com.vultus.demo.autocapture.SelectedFrameConsumer
import com.vultus.demo.model.AssetModelProvisioner
import com.vultus.sdk.AutoCaptureConfig
import com.vultus.sdk.AutoCaptureSession
import com.vultus.sdk.CaptureIssue
import java.io.File
import java.nio.ByteBuffer
import java.util.concurrent.atomic.AtomicInteger

/**
 * Deterministic on-device check of the T16 automatic capture path (ARM64 `.so`, real BlazeFace).
 *
 * The licensed fixture is pushed by the operator to the app-specific external files directory
 * (`adb push bench/fixtures/faces/id01_a.jpg /sdcard/Android/data/com.vultus.demo/files/t16/`);
 * it is never packaged into the app or test APK. Nothing is written, logged or retained.
 */
class AutoCaptureInstrumentedTest : InstrumentationTestCase() {
    private class Tracked : AutoCloseable {
        val closes = AtomicInteger(0)
        override fun close() {
            closes.incrementAndGet()
        }
    }

    private class Yuv(val w: Int, val h: Int, val y: ByteArray, val u: ByteArray, val v: ByteArray) {
        fun raw(ts: Long) = RawCameraFrame(
            width = w,
            height = h,
            format = VultusFrameAdapter.YUV_420_888_FORMAT,
            rotationDegrees = 0,
            timestampNs = ts,
            yPlane = RawPlane(direct(y), w, 1),
            uPlane = RawPlane(direct(u), w / 2, 1),
            vPlane = RawPlane(direct(v), w / 2, 1),
        )

        private fun direct(b: ByteArray) = ByteBuffer.allocateDirect(b.size).apply { put(b); flip() }
    }

    private fun even(x: Double) = (Math.round(x / 2.0) * 2).toInt()

    private fun toYuv(bmp: Bitmap): Yuv {
        val w = bmp.width
        val h = bmp.height
        val px = IntArray(w * h)
        bmp.getPixels(px, 0, w, 0, 0, w, h)
        val y = ByteArray(w * h)
        val u = ByteArray((w / 2) * (h / 2))
        val v = ByteArray((w / 2) * (h / 2))
        for (row in 0 until h) {
            for (col in 0 until w) {
                val c = px[row * w + col]
                val r = Color.red(c).toDouble()
                val g = Color.green(c).toDouble()
                val b = Color.blue(c).toDouble()
                y[row * w + col] = (0.299 * r + 0.587 * g + 0.114 * b).toInt().coerceIn(0, 255).toByte()
                if (row % 2 == 0 && col % 2 == 0) {
                    val i = (row / 2) * (w / 2) + (col / 2)
                    u[i] = (-0.168736 * r - 0.331264 * g + 0.5 * b + 128.0).toInt().coerceIn(0, 255).toByte()
                    v[i] = (0.5 * r - 0.418688 * g - 0.081312 * b + 128.0).toInt().coerceIn(0, 255).toByte()
                }
            }
        }
        return Yuv(w, h, y, u, v)
    }

    private fun scene(w: Int, h: Int, face: Bitmap?, left: Float, top: Float): Yuv {
        val bmp = Bitmap.createBitmap(w, h, Bitmap.Config.ARGB_8888)
        val canvas = Canvas(bmp)
        canvas.drawColor(Color.rgb(128, 128, 128))
        if (face != null) canvas.drawBitmap(face, left, top, null)
        return toYuv(bmp).also { bmp.recycle() }
    }

    fun testFixtureSelectsOnceThroughAdapterBlazeFaceAndNativeSession() {
        val context = instrumentation.targetContext
        val fixture = File(context.getExternalFilesDir(null), "t16/id01_a.jpg")
        assertTrue("fixture must be pushed outside the APK: ${fixture.path}", fixture.isFile)
        val face = BitmapFactory.decodeFile(fixture.path)
        assertNotNull(face)
        val base = AutoCaptureSession.liveNativeCounts().toList()

        AssetModelProvisioner.provisionAndLoadDetector(context).use { engine ->
            val adapter = VultusFrameAdapter(EngineFrameAnalyzer(engine))
            val probe = adapter.process(scene(even(face.width.toDouble()), even(face.height.toDouble()), face, 0f, 0f).raw(1L)).analysis
            assertEquals(1, probe.facesDetected)
            val fcx = probe.topBoxX + probe.topBoxW / 2f
            val fcy = probe.topBoxY + probe.topBoxH / 2f
            val cw = even(probe.topBoxW / 0.45)
            val ch = even(cw * 1.25)
            val empty = scene(cw, ch, null, 0f, 0f)
            val shifted = scene(cw, ch, face, cw * 0.80f - fcx, ch / 2f - fcy)
            val centred = scene(cw, ch, face, cw / 2f - fcx, ch / 2f - fcy)

            val consumes = AtomicInteger(0)
            var openWhenConsumed = -1
            var current: Tracked? = null
            val integrity = FrameIntegrityConsumer(RealVultusPreprocessor)
            val coordinator = AutoCaptureCoordinator(
                config = AutoCaptureConfig(3, 60_000L, 0.30f),
                consumer = SelectedFrameConsumer { frame, outcome ->
                    consumes.incrementAndGet()
                    openWhenConsumed = current!!.closes.get()
                    integrity.consume(frame, outcome)
                },
            )
            val controller = CaptureSessionController(adapter = adapter, uiThrottleNs = 0L, modelReady = true, isDetectorMode = true)
            val (_, token) = controller.onUserStartRequested(hasCameraPermission = true)
            val sid = controller.activateCameraSession(token)!!
            coordinator.start(sid)

            fun feed(s: Yuv, ts: Long) {
                val tracked = Tracked()
                current = tracked
                controller.analyzeCloseable(sid, tracked, { raw, out -> coordinator.onAnalyzed(sid, raw, out) }) { s.raw(ts) }
                assertEquals(1, tracked.closes.get())
            }

            feed(empty, 10L)
            assertEquals(listOf(CaptureIssue.FACE_OUT_OF_FRAME), coordinator.currentState().issues)
            feed(shifted, 20L)
            assertTrue(CaptureIssue.FACE_OUT_OF_FRAME in coordinator.currentState().issues)
            assertEquals(0, consumes.get())
            feed(centred, 30L)
            assertEquals(AutoCapturePhase.CAPTURED, coordinator.currentState().phase)
            repeat(3) { feed(centred, 40L + it) }
            assertEquals(1, consumes.get())
            assertEquals(0, openWhenConsumed)
            assertEquals(1, coordinator.currentState().attemptsUsed)
            coordinator.release()
            controller.stopCapture(byUser = true)
        }
        face.recycle()
        assertEquals(base, AutoCaptureSession.liveNativeCounts().toList())
    }

    fun testTimeoutWithoutFramesUsesTheMonotonicClockOnDevice() {
        val coordinator = AutoCaptureCoordinator(config = AutoCaptureConfig(1, 300L, 0.30f))
        coordinator.start(1L)
        coordinator.tick()
        assertEquals(AutoCapturePhase.SEARCHING, coordinator.currentState().phase)
        Thread.sleep(350L)
        coordinator.tick()
        assertEquals(AutoCapturePhase.TIMED_OUT, coordinator.currentState().phase)
        coordinator.tick()
        coordinator.release()
    }
}
