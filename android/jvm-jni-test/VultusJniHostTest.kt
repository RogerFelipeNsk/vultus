import com.vultus.sdk.FrameDescriptor
import com.vultus.sdk.PixelFormat
import com.vultus.sdk.Rotation
import com.vultus.sdk.VultusEngine
import com.vultus.sdk.VultusException
import com.vultus.sdk.VultusSdk
import com.vultus.sdk.YuvRange
import java.io.File
import java.nio.ByteBuffer
import java.nio.file.Files
import java.util.concurrent.CountDownLatch
import java.util.concurrent.Executors
import java.util.concurrent.TimeUnit
import java.util.concurrent.atomic.AtomicInteger
import java.util.concurrent.atomic.AtomicReference

private fun check(cond: Boolean, msg: String) {
    if (!cond) throw AssertionError("FAILED: $msg")
}

private fun fillDirect(buf: ByteBuffer, data: ByteArray, offset: Int) {
    for (i in data.indices) {
        buf.put(offset + i, data[i])
    }
}

fun main() {
    check(VultusSdk.coreVersion() == "0.0.0", "coreVersion should be 0.0.0")

    // 1. Reproducer for ByteBuffer [position, limit) windowing on 1x1 RGB8
    val blackBytes = byteArrayOf(0, 0, 0)
    val whiteBytes = byteArrayOf(-1, -1, -1) // 255, 255, 255

    val compactBlack = ByteBuffer.allocateDirect(3).apply { put(blackBytes); flip() }
    val compactWhite = ByteBuffer.allocateDirect(3).apply { put(whiteBytes); flip() }
    val desc1x1 = FrameDescriptor(
        width = 1,
        height = 1,
        pixelFormat = PixelFormat.RGB8,
        yStride = 3,
    )
    val refBlack = VultusSdk.preprocessFrame(desc1x1, compactBlack)
    val refWhite = VultusSdk.preprocessFrame(desc1x1, compactWhite)
    check(refBlack.tensorDigestFnv1a != refWhite.tensorDigestFnv1a, "black and white digests must differ")

    val combined = ByteBuffer.allocateDirect(6).apply {
        put(blackBytes)
        put(whiteBytes)
        flip()
    }

    // position=0, limit=6 -> black, cursor preserved
    combined.position(0).limit(6)
    val resPos0 = VultusSdk.preprocessFrame(desc1x1, combined)
    check(resPos0.tensorDigestFnv1a == refBlack.tensorDigestFnv1a, "pos=0 must match compact black")
    check(combined.position() == 0 && combined.limit() == 6, "cursor after pos=0 must remain (0, 6)")

    // position=3, limit=6 -> white, matching position(3).slice() and compact white
    combined.position(3).limit(6)
    val slicedWhite = combined.slice()
    val resSlice = VultusSdk.preprocessFrame(desc1x1, slicedWhite)
    val resPos3 = VultusSdk.preprocessFrame(desc1x1, combined)
    check(resSlice.tensorDigestFnv1a == refWhite.tensorDigestFnv1a, "slice() must match compact white")
    check(resPos3.tensorDigestFnv1a == refWhite.tensorDigestFnv1a, "pos=3 must match compact white")
    check(combined.position() == 3 && combined.limit() == 6, "cursor after pos=3 must remain (3, 6)")

    // position=0, limit=3 -> black
    combined.position(0).limit(3)
    val resLim3 = VultusSdk.preprocessFrame(desc1x1, combined)
    check(resLim3.tensorDigestFnv1a == refBlack.tensorDigestFnv1a, "pos=0,lim=3 must match compact black")
    check(combined.position() == 0 && combined.limit() == 3, "cursor after lim=3 must remain (0, 3)")

    // position=5, limit=6 (remaining=1 < 3) -> InvalidFrame (1001)
    combined.limit(6).position(5)
    var caughtPos5 = false
    try {
        VultusSdk.preprocessFrame(desc1x1, combined)
    } catch (e: VultusException) {
        caughtPos5 = (e.numericCode == 1001 && e.codeStr == "VLT_INVALID_FRAME")
    }
    check(caughtPos5, "pos=5 (remaining=1) must throw VultusException(1001, VLT_INVALID_FRAME)")
    check(combined.position() == 5 && combined.limit() == 6, "cursor after error must remain (5, 6)")

    // position=0, limit=2 (remaining=2 < 3) -> InvalidFrame (1001)
    combined.position(0).limit(2)
    var caughtLim2 = false
    try {
        VultusSdk.preprocessFrame(desc1x1, combined)
    } catch (e: VultusException) {
        caughtLim2 = (e.numericCode == 1001 && e.codeStr == "VLT_INVALID_FRAME")
    }
    check(caughtLim2, "pos=0,lim=2 must throw VultusException(1001, VLT_INVALID_FRAME)")

    // Non-direct heap ByteBuffer must throw VultusException(1001, VLT_INVALID_FRAME)
    val heapBuf = ByteBuffer.wrap(blackBytes)
    var caughtHeap = false
    try {
        VultusSdk.preprocessFrame(desc1x1, heapBuf)
    } catch (e: VultusException) {
        caughtHeap = (e.numericCode == 1001 && e.codeStr == "VLT_INVALID_FRAME")
    }
    check(caughtHeap, "non-direct heap ByteBuffer must throw VultusException(1001, VLT_INVALID_FRAME)")

    // 2. Multi-plane NV21 (640x480) with non-zero position and reduced limit on both preprocessFrame and analyzeFrame
    val w = 640
    val h = 480
    val yRaw = ByteArray(w * h) { i -> ((i * 13 + 7) and 0xFF).toByte() }
    val uvRaw = ByteArray(w * (h / 2)) { i -> ((i * 29 + 53) and 0xFF).toByte() }

    val yCompact = ByteBuffer.allocateDirect(yRaw.size).apply { put(yRaw); flip() }
    val uCompact = ByteBuffer.allocateDirect(uvRaw.size).apply { put(uvRaw); flip() }

    val yLead = 17
    val yTrail = 23
    val uLead = 29
    val uTrail = 31
    val yPadded = ByteBuffer.allocateDirect(yLead + yRaw.size + yTrail).apply {
        for (i in 0 until capacity()) put(i, 0x5A.toByte())
        fillDirect(this, yRaw, yLead)
        position(yLead)
        limit(yLead + yRaw.size)
    }
    val uPadded = ByteBuffer.allocateDirect(uLead + uvRaw.size + uTrail).apply {
        for (i in 0 until capacity()) put(i, 0xA5.toByte())
        fillDirect(this, uvRaw, uLead)
        position(uLead)
        limit(uLead + uvRaw.size)
    }

    val yuvDesc = FrameDescriptor(
        width = w,
        height = h,
        pixelFormat = PixelFormat.NV21,
        yuvRange = YuvRange.FULL,
        rotation = Rotation.DEG_90,
        mirrored = true,
        timestampNs = 999L,
        yStride = w,
        uStride = w,
        uPixelStride = 2,
    )

    val yuvCompactRes = VultusSdk.preprocessFrame(yuvDesc, yCompact, uCompact)
    val yuvPaddedRes = VultusSdk.preprocessFrame(yuvDesc, yPadded, uPadded)
    check(yuvCompactRes == yuvPaddedRes, "offset/limit NV21 must match compact NV21")
    check(yPadded.position() == yLead && yPadded.limit() == yLead + yRaw.size, "yPadded cursor preserved")
    check(uPadded.position() == uLead && uPadded.limit() == uLead + uvRaw.size, "uPadded cursor preserved")

    // Also test VultusEngine.analyzeFrame when cached models are available locally
    val bfFile = File("models/cache/blazeface-short-range-onnx/blaze_face_short_range.onnx")
    val sfFile = File("models/cache/sface-2021dec-onnx/face_recognition_sface_2021dec.onnx")
    if (bfFile.isFile && sfFile.isFile) {
        val bfSha = "2d83bf713a7bf67b1d8d65b3d4eb297a4f1029bce51cf0d9f7723046648f10a7"
        val sfSha = "0ba9fbfa01b5270c96627c4ef784da859931e02f04419c829e83484087c34e79"
        val engine = VultusEngine.load(bfFile.path, bfSha, sfFile.path, sfSha)
        engine.use { eng ->
            val aCompact = eng.analyzeFrame(yuvDesc, yCompact, uCompact)
            val aPadded = eng.analyzeFrame(yuvDesc, yPadded, uPadded)
            check(aCompact == aPadded, "analyzeFrame offset/limit NV21 must match compact NV21")
            check(yPadded.position() == yLead && uPadded.position() == uLead, "analyzeFrame preserves cursors")

            // Truncated U plane limit -> InvalidFrame
            uPadded.limit(uLead + uvRaw.size - 1)
            var caughtShortU = false
            try {
                eng.analyzeFrame(yuvDesc, yPadded, uPadded)
            } catch (e: VultusException) {
                caughtShortU = (e.numericCode == 1001 && e.codeStr == "VLT_INVALID_FRAME")
            }
            check(caughtShortU, "truncated U plane limit must throw VLT_INVALID_FRAME")
        }

        // Closed engine handle must throw VLT_INFERENCE_FAILED cleanly
        var caughtClosed = false
        try {
            engine.analyzeFrame(yuvDesc, yCompact, uCompact)
        } catch (e: VultusException) {
            caughtClosed = (e.numericCode == 5001 && e.codeStr == "VLT_INFERENCE_FAILED")
        }
        check(caughtClosed, "closed VultusEngine must throw VLT_INFERENCE_FAILED")
    }

    // 3. Detector-only VultusEngine.loadDetector lifecycle, invalid models, error recovery, idempotent close, and concurrency
    if (bfFile.isFile) {
        val bfSha = "2d83bf713a7bf67b1d8d65b3d4eb297a4f1029bce51cf0d9f7723046648f10a7"

        // 3a. Missing model -> VLT_INFERENCE_FAILED
        var caughtMissing = false
        try {
            VultusEngine.loadDetector("/nonexistent/missing_blazeface.onnx", bfSha)
        } catch (e: VultusException) {
            caughtMissing = (e.numericCode == 5001 && e.codeStr == "VLT_INFERENCE_FAILED")
        }
        check(caughtMissing, "loadDetector missing file must throw VLT_INFERENCE_FAILED")

        // 3b. Bad SHA-256 -> VLT_INFERENCE_FAILED
        var caughtBadSha = false
        try {
            VultusEngine.loadDetector(bfFile.path, "0".repeat(64))
        } catch (e: VultusException) {
            caughtBadSha = (e.numericCode == 5001 && e.codeStr == "VLT_INFERENCE_FAILED")
        }
        check(caughtBadSha, "loadDetector bad SHA-256 must throw VLT_INFERENCE_FAILED")

        // 3c. Corrupted ONNX bytes with matching SHA -> VLT_INFERENCE_FAILED
        val tmpCorrupt = Files.createTempFile("vultus_corrupt_bf_", ".onnx").toFile()
        try {
            val corruptBytes = ByteArray(1024) { idx -> (idx * 7).toByte() }
            tmpCorrupt.writeBytes(corruptBytes)
            val corruptSha = java.security.MessageDigest.getInstance("SHA-256")
                .digest(corruptBytes)
                .joinToString("") { "%02x".format(it) }
            var caughtCorrupt = false
            try {
                VultusEngine.loadDetector(tmpCorrupt.absolutePath, corruptSha)
            } catch (e: VultusException) {
                caughtCorrupt = (e.numericCode == 5001 && e.codeStr == "VLT_INFERENCE_FAILED")
            }
            check(caughtCorrupt, "loadDetector invalid ONNX must throw VLT_INFERENCE_FAILED")
        } finally {
            tmpCorrupt.delete()
        }

        // 3d. Valid loadDetector -> error followed by success -> idempotent close -> call after close
        val detEngine = VultusEngine.loadDetector(bfFile.path, bfSha)
        var caughtBadFrame = false
        try {
            detEngine.analyzeFrame(
                FrameDescriptor(
                    width = w,
                    height = h,
                    pixelFormat = PixelFormat.NV21,
                    yStride = w - 1,
                    uStride = w,
                    uPixelStride = 2,
                ),
                yCompact,
                uCompact,
            )
        } catch (e: VultusException) {
            caughtBadFrame = (e.numericCode == 1001 && e.codeStr == "VLT_INVALID_FRAME")
        }
        check(caughtBadFrame, "detector analyzeFrame invalid stride must throw VLT_INVALID_FRAME")

        val noFaceOutcome = detEngine.analyzeFrame(yuvDesc, yCompact, uCompact)
        check(noFaceOutcome.facesDetected == 0, "synthetic frame must detect 0 faces")
        check(noFaceOutcome.embedding == null, "loadDetector must not extract SFace embeddings")
        check(noFaceOutcome.embeddingDigestFnv1a == 0L, "loadDetector embeddingDigest must be 0")

        // Idempotent close
        detEngine.close()
        detEngine.close()
        detEngine.close()

        var caughtAfterClose = false
        try {
            detEngine.analyzeFrame(yuvDesc, yCompact, uCompact)
        } catch (e: VultusException) {
            caughtAfterClose = (e.numericCode == 5001 && e.codeStr == "VLT_INFERENCE_FAILED")
        }
        check(caughtAfterClose, "detector analyzeFrame after close must throw VLT_INFERENCE_FAILED")

        // 3e. Concurrency: parallel analyzeFrame calls racing with close() must never crash or panic
        val concurrentEngine = VultusEngine.loadDetector(bfFile.path, bfSha)
        val workers = 4
        val pool = Executors.newFixedThreadPool(workers + 1)
        val startLatch = CountDownLatch(1)
        val doneLatch = CountDownLatch(workers + 1)
        val unexpectedErr = AtomicReference<Throwable?>(null)
        val successCount = AtomicInteger(0)
        val closedErrCount = AtomicInteger(0)

        for (tIdx in 0 until workers) {
            pool.submit {
                try {
                    val localY = ByteBuffer.allocateDirect(w * h).apply { put(yRaw); flip() }
                    val localUv = ByteBuffer.allocateDirect(w * (h / 2)).apply { put(uvRaw); flip() }
                    startLatch.await()
                    for (iter in 0 until 8) {
                        try {
                            val r = concurrentEngine.analyzeFrame(yuvDesc, localY, localUv)
                            check(r.embedding == null, "concurrent detector must not produce embedding")
                            successCount.incrementAndGet()
                        } catch (e: VultusException) {
                            if (e.numericCode == 5001 && e.codeStr == "VLT_INFERENCE_FAILED") {
                                closedErrCount.incrementAndGet()
                            } else {
                                throw e
                            }
                        }
                    }
                } catch (t: Throwable) {
                    unexpectedErr.compareAndSet(null, t)
                } finally {
                    doneLatch.countDown()
                }
            }
        }
        pool.submit {
            try {
                startLatch.await()
                Thread.sleep(5)
                concurrentEngine.close()
                concurrentEngine.close()
            } catch (t: Throwable) {
                unexpectedErr.compareAndSet(null, t)
            } finally {
                doneLatch.countDown()
            }
        }

        startLatch.countDown()
        check(doneLatch.await(30, TimeUnit.SECONDS), "concurrency test timed out")
        pool.shutdownNow()
        unexpectedErr.get()?.let { throw AssertionError("unexpected concurrency failure", it) }
        check(successCount.get() + closedErrCount.get() == workers * 8, "all concurrent calls accounted for")
    }

    println("JVM_JNI_TEST_OK black=${resPos0.tensorDigestFnv1a} white=${resPos3.tensorDigestFnv1a} nv21=${yuvPaddedRes.tensorDigestFnv1a}")
}
