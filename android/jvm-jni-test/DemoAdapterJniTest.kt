import com.vultus.demo.BlazeFaceModelRegistry
import com.vultus.demo.CaptureSessionController
import com.vultus.demo.CaptureStatus
import com.vultus.demo.CropWindow
import com.vultus.demo.EngineFrameAnalyzer
import com.vultus.demo.FrameAdapterException
import com.vultus.demo.FrameExecutionOutcome
import com.vultus.demo.FrameRejectionReason
import com.vultus.demo.ModelVerifier
import com.vultus.demo.PreviewGeometry
import com.vultus.demo.RawCameraFrame
import com.vultus.demo.RawPlane
import com.vultus.demo.RealVultusPreprocessor
import com.vultus.demo.UprightBox
import com.vultus.demo.VultusFrameAdapter
import com.vultus.sdk.FrameDescriptor
import com.vultus.sdk.PixelFormat
import com.vultus.sdk.Rotation
import com.vultus.sdk.VultusSdk
import com.vultus.sdk.YuvRange
import java.awt.image.BufferedImage
import java.io.File
import java.nio.ByteBuffer
import java.util.concurrent.atomic.AtomicInteger
import javax.imageio.ImageIO
import kotlin.math.abs

private fun check(cond: Boolean, msg: String) {
    if (!cond) throw AssertionError("FAILED: $msg")
}

private class TrackedCloseable : AutoCloseable {
    val closeCount = AtomicInteger(0)

    override fun close() {
        closeCount.incrementAndGet()
    }
}

private fun allocatePaddedPlane(
    rowsData: ByteArray,
    samplesPerRow: Int,
    rows: Int,
    pixelStride: Int,
    rowStride: Int,
    leadPadding: Int,
    trailPadding: Int,
): ByteBuffer {
    val minSpan = (rows - 1) * rowStride + (samplesPerRow - 1) * pixelStride + 1
    val buf = ByteBuffer.allocateDirect(leadPadding + minSpan + trailPadding)
    for (i in 0 until buf.capacity()) {
        buf.put(i, 0x5A.toByte())
    }
    for (r in 0 until rows) {
        for (c in 0 until samplesPerRow) {
            val dst = leadPadding + r * rowStride + c * pixelStride
            buf.put(dst, rowsData[r * samplesPerRow + c])
        }
    }
    buf.position(leadPadding)
    buf.limit(leadPadding + minSpan)
    return buf
}

private fun buildCompactI420Reference(
    w: Int,
    h: Int,
    rotation: Rotation,
    yVals: ByteArray,
    uVals: ByteArray,
    vVals: ByteArray,
) = VultusSdk.preprocessFrame(
    FrameDescriptor(
        width = w,
        height = h,
        pixelFormat = PixelFormat.I420,
        yuvRange = YuvRange.FULL,
        rotation = rotation,
        mirrored = false,
        timestampNs = 777L,
        yStride = w,
        uStride = w / 2,
        vStride = w / 2,
    ),
    ByteBuffer.allocateDirect(yVals.size).apply { put(yVals); flip() },
    ByteBuffer.allocateDirect(uVals.size).apply { put(uVals); flip() },
    ByteBuffer.allocateDirect(vVals.size).apply { put(vVals); flip() },
)

fun main() {
    val adapter = VultusFrameAdapter(RealVultusPreprocessor)

    // Asymmetric 4x2 fixture with non-uniform Y and distinct U vs V
    val w = 4
    val h = 2
    val yVals = byteArrayOf(12, 48, 104, 176.toByte(), 212.toByte(), 228.toByte(), 242.toByte(), 255.toByte())
    val uVals = byteArrayOf(35, 225.toByte())
    val vVals = byteArrayOf(230.toByte(), 28)

    // 1. Padded prefix + row padding + reduced limit matching independent compact reference (cursor preserved)
    val yLead = 17
    val uLead = 11
    val vLead = 19
    val yStride = 7
    val uStride = 5
    val vStride = 6

    val yPadded = allocatePaddedPlane(yVals, w, h, 1, yStride, yLead, 13)
    val uPadded = allocatePaddedPlane(uVals, w / 2, h / 2, 1, uStride, uLead, 7)
    val vPadded = allocatePaddedPlane(vVals, w / 2, h / 2, 1, vStride, vLead, 9)

    val refDeg0 = buildCompactI420Reference(w, h, Rotation.DEG_0, yVals, uVals, vVals)
    val outPadded = adapter.process(
        RawCameraFrame(
            width = w,
            height = h,
            format = VultusFrameAdapter.YUV_420_888_FORMAT,
            rotationDegrees = 0,
            timestampNs = 777L,
            yPlane = RawPlane(yPadded, yStride, 1),
            uPlane = RawPlane(uPadded, uStride, 1),
            vPlane = RawPlane(vPadded, vStride, 1),
        ),
    )
    check(outPadded.analysis == refDeg0, "padded 4x2 YUV_420_888 must match compact I420 reference")
    check(yPadded.position() == yLead && yPadded.limit() == yLead + (h - 1) * yStride + w, "yPadded cursor preserved")
    check(uPadded.position() == uLead && uPadded.limit() == uLead + (w / 2), "uPadded cursor preserved")
    check(vPadded.position() == vLead && vPadded.limit() == vLead + (w / 2), "vPadded cursor preserved")

    // 2. Interleaved pixelStride = 2 with shared VU buffer ending at exact last byte (zero trailing padding)
    val sharedVu = ByteBuffer.allocateDirect(4).apply {
        put(0, vVals[0])
        put(1, uVals[0])
        put(2, vVals[1])
        put(3, uVals[1])
    }
    val vExact = sharedVu.duplicate().apply { position(0); limit(3) }
    val uExact = sharedVu.duplicate().apply { position(1); limit(4) }
    val yExact = ByteBuffer.allocateDirect(yVals.size).apply { put(yVals); flip() }

    val outInterleaved = adapter.process(
        RawCameraFrame(
            width = w,
            height = h,
            format = VultusFrameAdapter.YUV_420_888_FORMAT,
            rotationDegrees = 0,
            timestampNs = 777L,
            yPlane = RawPlane(yExact, w, 1),
            uPlane = RawPlane(uExact, 4, 2),
            vPlane = RawPlane(vExact, 4, 2),
        ),
    )
    check(outInterleaved.analysis == refDeg0, "interleaved ps=2 without trailing padding must match compact reference")

    // 3. All 4 rotations (0, 90, 180, 270) match independent compact reference and yield 4 distinct digests
    val digests = mutableSetOf<Long>()
    for ((deg, rot) in listOf(0 to Rotation.DEG_0, 90 to Rotation.DEG_90, 180 to Rotation.DEG_180, 270 to Rotation.DEG_270)) {
        val refRot = buildCompactI420Reference(w, h, rot, yVals, uVals, vVals)
        val outRot = adapter.process(
            RawCameraFrame(
                width = w,
                height = h,
                format = VultusFrameAdapter.YUV_420_888_FORMAT,
                rotationDegrees = deg,
                timestampNs = 777L,
                yPlane = RawPlane(yPadded, yStride, 1),
                uPlane = RawPlane(uPadded, uStride, 1),
                vPlane = RawPlane(vPadded, vStride, 1),
            ),
        )
        val (expW, expH) = if (deg == 90 || deg == 270) h to w else w to h
        check(outRot.analysis.uprightWidth == expW && outRot.analysis.uprightHeight == expH, "upright dims for deg=$deg")
        check(outRot.analysis == refRot, "rotation $deg must match compact reference")
        digests.add(outRot.analysis.tensorDigestFnv1a)
    }
    check(digests.size == 4, "all 4 rotations (incl. 0 vs 180 and 90 vs 270) must produce distinct digests")

    // Verify mirrored=false (CameraX) differs from mirrored=true on asymmetric fixture
    val refMirroredTrue = VultusSdk.preprocessFrame(
        FrameDescriptor(
            width = w,
            height = h,
            pixelFormat = PixelFormat.I420,
            yuvRange = YuvRange.FULL,
            rotation = Rotation.DEG_0,
            mirrored = true,
            timestampNs = 777L,
            yStride = w,
            uStride = w / 2,
            vStride = w / 2,
        ),
        ByteBuffer.allocateDirect(yVals.size).apply { put(yVals); flip() },
        ByteBuffer.allocateDirect(uVals.size).apply { put(uVals); flip() },
        ByteBuffer.allocateDirect(vVals.size).apply { put(vVals); flip() },
    )
    check(outPadded.analysis.tensorDigestFnv1a != refMirroredTrue.tensorDigestFnv1a, "mirrored=false must differ from mirrored=true")

    // 4. Partial cropRect inside 8x4 frame with non-zero original buffer positions & ps=2
    val fullW = 8
    val fullH = 4
    val fullY = ByteArray(fullW * fullH) { i -> ((i * 9 + 11) and 0xFF).toByte() }
    val fullU = ByteArray((fullW / 2) * (fullH / 2)) { i -> ((i * 17 + 30) and 0xFF).toByte() }
    val fullV = ByteArray((fullW / 2) * (fullH / 2)) { i -> ((i * 31 + 190) and 0xFF).toByte() }

    val cropLeft = 2
    val cropTop = 2
    val cropW = 4
    val cropH = 2
    val subY = ByteArray(cropW * cropH)
    for (r in 0 until cropH) {
        for (c in 0 until cropW) {
            subY[r * cropW + c] = fullY[(cropTop + r) * fullW + (cropLeft + c)]
        }
    }
    val subU = ByteArray((cropW / 2) * (cropH / 2))
    val subV = ByteArray((cropW / 2) * (cropH / 2))
    for (r in 0 until cropH / 2) {
        for (c in 0 until cropW / 2) {
            val idx = (cropTop / 2 + r) * (fullW / 2) + (cropLeft / 2 + c)
            subU[r * (cropW / 2) + c] = fullU[idx]
            subV[r * (cropW / 2) + c] = fullV[idx]
        }
    }
    val refCropped = buildCompactI420Reference(cropW, cropH, Rotation.DEG_90, subY, subU, subV)

    val fullYBuf = allocatePaddedPlane(fullY, fullW, fullH, 1, 10, 5, 3)
    val fullUBuf = allocatePaddedPlane(fullU, fullW / 2, fullH / 2, 2, 9, 3, 2)
    val fullVBuf = allocatePaddedPlane(fullV, fullW / 2, fullH / 2, 2, 11, 7, 2)

    val outCropped = adapter.process(
        RawCameraFrame(
            width = fullW,
            height = fullH,
            format = VultusFrameAdapter.YUV_420_888_FORMAT,
            rotationDegrees = 90,
            timestampNs = 777L,
            yPlane = RawPlane(fullYBuf, 10, 1),
            uPlane = RawPlane(fullUBuf, 9, 2),
            vPlane = RawPlane(fullVBuf, 11, 2),
            cropRect = CropWindow(cropLeft, cropTop, cropLeft + cropW, cropTop + cropH),
        ),
    )
    check(outCropped.analysis == refCropped, "partial cropRect with non-zero position and ps=2 must match compact cropped reference")
    check(fullYBuf.position() == 5 && fullUBuf.position() == 3 && fullVBuf.position() == 7, "cropRect preserves original cursors")

    // Short limit on cropped U plane must fail cleanly
    val savedULimit = fullUBuf.limit()
    val exactCropUEnd = 3 + (cropTop / 2) * 9 + (cropLeft / 2) * 2 + ((cropW / 2 - 1) * 2 + 1)
    fullUBuf.limit(exactCropUEnd - 1)
    var caughtCropShort = false
    try {
        adapter.process(
            RawCameraFrame(
                width = fullW,
                height = fullH,
                format = VultusFrameAdapter.YUV_420_888_FORMAT,
                rotationDegrees = 90,
                timestampNs = 777L,
                yPlane = RawPlane(fullYBuf, 10, 1),
                uPlane = RawPlane(fullUBuf, 9, 2),
                vPlane = RawPlane(fullVBuf, 11, 2),
                cropRect = CropWindow(cropLeft, cropTop, cropLeft + cropW, cropTop + cropH),
            ),
        )
    } catch (e: FrameAdapterException) {
        caughtCropShort = (e.reason == FrameRejectionReason.BUFFER_TOO_SHORT_FOR_CROP)
    } finally {
        fullUBuf.limit(savedULimit)
    }
    check(caughtCropShort, "short U limit on partial cropRect must fail with BUFFER_TOO_SHORT_FOR_CROP")

    // 5. Controller shared finally + error recovery + next valid frame against real JNI
    val controller = CaptureSessionController(adapter)
    val (_, bindTok) = controller.onUserStartRequested(hasCameraPermission = true)
    val sessionId = controller.activateCameraSession(bindTok)
        ?: throw AssertionError("expected active session")

    // 5a. Limit reduced by 1 byte on Y -> controlled error, close=1, count=0
    val shortY = ByteBuffer.allocateDirect(yVals.size).apply { put(yVals); flip(); limit(yVals.size - 1) }
    val closeShort = TrackedCloseable()
    val resShort = controller.analyzeCloseable(sessionId, closeShort) {
        RawCameraFrame(
            width = w,
            height = h,
            format = VultusFrameAdapter.YUV_420_888_FORMAT,
            rotationDegrees = 0,
            timestampNs = 1L,
            yPlane = RawPlane(shortY, w, 1),
            uPlane = RawPlane(uExact, 4, 2),
            vPlane = RawPlane(vExact, 4, 2),
        )
    }
    check(resShort is FrameExecutionOutcome.Rejected, "short limit by 1 byte must reject cleanly")
    check(closeShort.closeCount.get() == 1, "short limit error must close frame exactly once")
    check(controller.currentState().acceptedFrames == 0L, "failed frame must not increment acceptedFrames")

    // 5b. Extraction failure before adapter -> close=1, count=0
    val closeExtractErr = TrackedCloseable()
    val resExtractErr = controller.analyzeCloseable(sessionId, closeExtractErr) {
        throw FrameAdapterException(FrameRejectionReason.INVALID_PLANE_COUNT, 1001, "VLT_INVALID_FRAME", "3 planes required")
    }
    check(resExtractErr is FrameExecutionOutcome.Rejected, "extraction error must be caught cleanly")
    check(closeExtractErr.closeCount.get() == 1, "extraction error must close frame via shared finally")
    check(controller.currentState().acceptedFrames == 0L, "extraction error must not increment acceptedFrames")

    // 5c. Invalid stride -> core VultusException, close=1, count=0
    val closeBadStride = TrackedCloseable()
    val resBadStride = controller.analyzeCloseable(sessionId, closeBadStride) {
        RawCameraFrame(
            width = w,
            height = h,
            format = VultusFrameAdapter.YUV_420_888_FORMAT,
            rotationDegrees = 0,
            timestampNs = 2L,
            yPlane = RawPlane(yExact, w - 1, 1),
            uPlane = RawPlane(uExact, 4, 2),
            vPlane = RawPlane(vExact, 4, 2),
        )
    }
    check(resBadStride is FrameExecutionOutcome.Rejected, "invalid stride must reject cleanly")
    check(closeBadStride.closeCount.get() == 1, "invalid stride error must close frame once")
    check(controller.currentState().acceptedFrames == 0L, "invalid stride must not increment acceptedFrames")

    // 5d. Next valid frame after errors -> Accepted, close=1, count=1, status=ACTIVE
    val closeValid = TrackedCloseable()
    val resValid = controller.analyzeCloseable(sessionId, closeValid) {
        RawCameraFrame(
            width = w,
            height = h,
            format = VultusFrameAdapter.YUV_420_888_FORMAT,
            rotationDegrees = 0,
            timestampNs = 3L,
            yPlane = RawPlane(yPadded, yStride, 1),
            uPlane = RawPlane(uPadded, uStride, 1),
            vPlane = RawPlane(vPadded, vStride, 1),
        )
    }
    check(resValid is FrameExecutionOutcome.Accepted, "next valid frame must succeed after errors")
    check(closeValid.closeCount.get() == 1, "valid frame must close once")
    check(controller.currentState().acceptedFrames == 1L, "acceptedFrames must be 1 after valid frame")
    check(controller.currentState().status == CaptureStatus.ACTIVE, "status must recover to ACTIVE")

    // 6. Real BlazeFace detection via loadDetector + id01_a.jpg external fixture + padded YUV_420_888 + ViewPort crop + no-face
    val bfFile = File("models/cache/blazeface-short-range-onnx/${BlazeFaceModelRegistry.FILE_NAME}")
    val fixtureFile = File("bench/fixtures/faces/id01_a.jpg")
    check(bfFile.isFile, "BlazeFace ONNX must exist at ${bfFile.path}")
    check(fixtureFile.isFile, "Approved fixture id01_a.jpg must exist at ${fixtureFile.path} (run `cargo xtask fetch-fixtures`)")

    val img = ImageIO.read(fixtureFile)
    val imgW = img.width
    val imgH = img.height
    check(imgW == 400 && imgH == 614, "id01_a.jpg dimensions must be 400x614")

    val yPlaneData = ByteArray(imgW * imgH)
    val uPlaneData = ByteArray((imgW / 2) * (imgH / 2))
    val vPlaneData = ByteArray((imgW / 2) * (imgH / 2))
    encodeRgbImageToYuv420Full(img, yPlaneData, uPlaneData, vPlaneData)

    ModelVerifier.loadValidatedDetector(bfFile).use { engine ->
        val detAdapter = VultusFrameAdapter(EngineFrameAnalyzer(engine))
        val detController = CaptureSessionController(
            adapter = detAdapter,
            uiThrottleNs = 0L,
            modelReady = true,
            isDetectorMode = true,
        )
        val (_, detTok) = detController.onUserStartRequested(hasCameraPermission = true)
        val detSid = detController.activateCameraSession(detTok)
            ?: throw AssertionError("expected active detector session")

        // 6a. Compact I420 reference via engine.analyzeFrame
        val refOutcome = engine.analyzeFrame(
            FrameDescriptor(
                width = imgW,
                height = imgH,
                pixelFormat = PixelFormat.I420,
                yuvRange = YuvRange.FULL,
                rotation = Rotation.DEG_0,
                mirrored = false,
                timestampNs = 100L,
                yStride = imgW,
                uStride = imgW / 2,
                vStride = imgW / 2,
            ),
            ByteBuffer.allocateDirect(yPlaneData.size).apply { put(yPlaneData); flip() },
            ByteBuffer.allocateDirect(uPlaneData.size).apply { put(uPlaneData); flip() },
            ByteBuffer.allocateDirect(vPlaneData.size).apply { put(vPlaneData); flip() },
        )
        check(refOutcome.facesDetected == 1, "id01_a.jpg must detect 1 face in compact I420 reference")
        check(refOutcome.embedding == null && refOutcome.embeddingDigestFnv1a == 0L, "detector-only must not produce embedding")

        // 6b. Padded YUV_420_888 through CaptureSessionController + VultusFrameAdapter -> Kotlin -> JNI -> Rust
        val yFixBuf = allocatePaddedPlane(yPlaneData, imgW, imgH, 1, imgW + 17, 13, 11)
        val uFixBuf = allocatePaddedPlane(uPlaneData, imgW / 2, imgH / 2, 1, (imgW / 2) + 9, 7, 5)
        val vFixBuf = allocatePaddedPlane(vPlaneData, imgW / 2, imgH / 2, 1, (imgW / 2) + 11, 19, 7)

        val fixCloseable = TrackedCloseable()
        val fixOutcome = detController.analyzeCloseable(detSid, fixCloseable) {
            RawCameraFrame(
                width = imgW,
                height = imgH,
                format = VultusFrameAdapter.YUV_420_888_FORMAT,
                rotationDegrees = 0,
                timestampNs = 100L,
                yPlane = RawPlane(yFixBuf, imgW + 17, 1),
                uPlane = RawPlane(uFixBuf, (imgW / 2) + 9, 1),
                vPlane = RawPlane(vFixBuf, (imgW / 2) + 11, 1),
            )
        }
        check(fixCloseable.closeCount.get() == 1, "fixture frame must close once")
        check(fixOutcome is FrameExecutionOutcome.Accepted, "fixture frame must be accepted")
        val acceptedFix = (fixOutcome as FrameExecutionOutcome.Accepted).result.analysis
        check(acceptedFix.facesDetected == 1, "adapter -> JNI -> Rust must detect 1 face on id01_a.jpg")
        check(acceptedFix.tensorDigestFnv1a == refOutcome.tensorDigestFnv1a, "padded YUV_420_888 fixture tensor must match compact I420 reference")
        check(abs(acceptedFix.topBoxX - refOutcome.topBoxX) < 1e-4f, "topBoxX must match compact reference")
        check(abs(acceptedFix.topBoxY - refOutcome.topBoxY) < 1e-4f, "topBoxY must match compact reference")
        check(acceptedFix.topBoxW > 40f && acceptedFix.topBoxH > 40f, "detected bbox must have realistic size")
        check(acceptedFix.topConfidence > 0.5f, "detected confidence must exceed 0.5")
        check(acceptedFix.embedding == null && acceptedFix.embeddingDigestFnv1a == 0L, "detector mode must have null embedding")

        val snapFace = detController.currentState()
        check(snapFace.facesDetected == 1 && snapFace.topBox != null && snapFace.topConfidence != null, "controller state must expose box and confidence")
        val previewBox = PreviewGeometry.sdkBboxToPreviewRect(
            bbox = snapFace.topBox!!,
            uprightWidth = imgW.toFloat(),
            uprightHeight = imgH.toFloat(),
            previewWidth = 360f,
            previewHeight = 640f,
            isPreviewMirrored = true,
        )
        check(!previewBox.isEmpty && previewBox.width > 20f && previewBox.height > 20f, "mapped preview box must be non-empty")

        // 6c. Odd ViewPort crop alignment on id01_a.jpg -> aligned to even YUV 4:2:0 without rejecting session
        val oddViewPort = CropWindow(left = 3, top = 5, right = imgW - 3, bottom = imgH - 5)
        val alignedEvenCrop = PreviewGeometry.alignCropForYuv420(oddViewPort, imgW, imgH)
        val cropClose = TrackedCloseable()
        val cropOutcome = detController.analyzeCloseable(detSid, cropClose) {
            RawCameraFrame(
                width = imgW,
                height = imgH,
                format = VultusFrameAdapter.YUV_420_888_FORMAT,
                rotationDegrees = 0,
                timestampNs = 150L,
                yPlane = RawPlane(yFixBuf, imgW + 17, 1),
                uPlane = RawPlane(uFixBuf, (imgW / 2) + 9, 1),
                vPlane = RawPlane(vFixBuf, (imgW / 2) + 11, 1),
                cropRect = alignedEvenCrop,
                previewCropRect = oddViewPort,
            )
        }
        check(cropClose.closeCount.get() == 1, "odd-viewport cropped frame must close once")
        check(cropOutcome is FrameExecutionOutcome.Accepted, "aligned ViewPort crop must succeed without killing session")
        val cropRes = (cropOutcome as FrameExecutionOutcome.Accepted).result.analysis
        check(cropRes.facesDetected == 1, "cropped id01_a.jpg must still detect 1 face")

        // 6d. No-face synthetic YUV_420_888 frame -> facesDetected = 0 and topBox cleared
        val nfW = 320
        val nfH = 240
        val nfY = ByteBuffer.allocateDirect(nfW * nfH).apply {
            for (i in 0 until capacity()) put(i, 115.toByte())
            position(0); limit(capacity())
        }
        val nfU = ByteBuffer.allocateDirect((nfW / 2) * (nfH / 2)).apply {
            for (i in 0 until capacity()) put(i, 128.toByte())
            position(0); limit(capacity())
        }
        val nfV = ByteBuffer.allocateDirect((nfW / 2) * (nfH / 2)).apply {
            for (i in 0 until capacity()) put(i, 128.toByte())
            position(0); limit(capacity())
        }
        val nfClose = TrackedCloseable()
        val nfOutcome = detController.analyzeCloseable(detSid, nfClose) {
            RawCameraFrame(
                width = nfW,
                height = nfH,
                format = VultusFrameAdapter.YUV_420_888_FORMAT,
                rotationDegrees = 0,
                timestampNs = 200L,
                yPlane = RawPlane(nfY, nfW, 1),
                uPlane = RawPlane(nfU, nfW / 2, 1),
                vPlane = RawPlane(nfV, nfW / 2, 1),
            )
        }
        check(nfClose.closeCount.get() == 1, "no-face frame must close once")
        check(nfOutcome is FrameExecutionOutcome.Accepted, "no-face frame must be accepted")
        check((nfOutcome as FrameExecutionOutcome.Accepted).result.analysis.facesDetected == 0, "no-face frame must report 0 faces")
        check(detController.currentState().facesDetected == 0, "controller facesDetected must reset to 0")
        check(detController.currentState().topBox == null, "controller topBox must be cleared when no face")
        check(detController.currentState().topConfidence == null, "controller topConfidence must be cleared when no face")

        println(
            "DEMO_ADAPTER_JNI_OK deg0=${outPadded.analysis.tensorDigestFnv1a} " +
                "cropped=${outCropped.analysis.tensorDigestFnv1a} distinctRotations=${digests.size} " +
                "id01_faces=${acceptedFix.facesDetected} id01_conf=${acceptedFix.topConfidence}",
        )
    }
}

private fun encodeRgbImageToYuv420Full(
    img: BufferedImage,
    yOut: ByteArray,
    uOut: ByteArray,
    vOut: ByteArray,
) {
    val w = img.width
    val h = img.height
    for (row in 0 until h) {
        for (col in 0 until w) {
            val rgb = img.getRGB(col, row)
            val r = ((rgb ushr 16) and 0xFF).toDouble()
            val g = ((rgb ushr 8) and 0xFF).toDouble()
            val b = (rgb and 0xFF).toDouble()
            val y = (0.299 * r + 0.587 * g + 0.114 * b).toInt().coerceIn(0, 255)
            yOut[row * w + col] = y.toByte()
            if (row % 2 == 0 && col % 2 == 0) {
                val u = (-0.168736 * r - 0.331264 * g + 0.5 * b + 128.0).toInt().coerceIn(0, 255)
                val v = (0.5 * r - 0.418688 * g - 0.081312 * b + 128.0).toInt().coerceIn(0, 255)
                val cIdx = (row / 2) * (w / 2) + (col / 2)
                uOut[cIdx] = u.toByte()
                vOut[cIdx] = v.toByte()
            }
        }
    }
}
