package com.vultus.demo

import com.vultus.sdk.FrameAnalysisResult
import com.vultus.sdk.FrameDescriptor
import com.vultus.sdk.PixelFormat
import com.vultus.sdk.Rotation
import com.vultus.sdk.VultusException
import com.vultus.sdk.YuvRange
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNotEquals
import org.junit.Assert.assertThrows
import org.junit.Assert.assertTrue
import org.junit.Test
import java.nio.ByteBuffer

class VultusFrameAdapterTest {
    @Test
    fun `forwards asymmetric 4x2 frame with prefix padding and reduced limit matching compact reference`() {
        val w = 4
        val h = 2
        val yVals = byteArrayOf(10, 40, 90, 140.toByte(), 200.toByte(), 220.toByte(), 240.toByte(), 255.toByte())
        val uVals = byteArrayOf(60, 180.toByte())
        val vVals = byteArrayOf(210.toByte(), 45)

        val compactRef = ReferencePreprocessor()
        val compactDesc = FrameDescriptor(
            width = w,
            height = h,
            pixelFormat = PixelFormat.I420,
            yuvRange = YuvRange.FULL,
            rotation = Rotation.DEG_0,
            mirrored = false,
            timestampNs = 100L,
            yStride = w,
            uStride = w / 2,
            uPixelStride = 1,
            vStride = w / 2,
            vPixelStride = 1,
        )
        val compactOut = compactRef.preprocessFrame(
            compactDesc,
            ByteBuffer.allocateDirect(yVals.size).apply { put(yVals); flip() },
            ByteBuffer.allocateDirect(uVals.size).apply { put(uVals); flip() },
            ByteBuffer.allocateDirect(vVals.size).apply { put(vVals); flip() },
        )

        val yLead = 11
        val yStride = 6
        val yTrail = 9
        val uLead = 7
        val uStride = 4
        val uTrail = 5
        val vLead = 13
        val vStride = 5
        val vTrail = 3

        val yBuf = allocatePaddedPlane(yVals, w, h, 1, yStride, yLead, yTrail)
        val uBuf = allocatePaddedPlane(uVals, w / 2, h / 2, 1, uStride, uLead, uTrail)
        val vBuf = allocatePaddedPlane(vVals, w / 2, h / 2, 1, vStride, vLead, vTrail)

        val ref = ReferencePreprocessor()
        val adapter = VultusFrameAdapter(ref)
        val paddedOut = adapter.process(
            RawCameraFrame(
                width = w,
                height = h,
                format = VultusFrameAdapter.YUV_420_888_FORMAT,
                rotationDegrees = 0,
                timestampNs = 100L,
                yPlane = RawPlane(yBuf, yStride, 1),
                uPlane = RawPlane(uBuf, uStride, 1),
                vPlane = RawPlane(vBuf, vStride, 1),
            ),
        )

        assertEquals(compactOut.uprightWidth, paddedOut.analysis.uprightWidth)
        assertEquals(compactOut.uprightHeight, paddedOut.analysis.uprightHeight)
        assertEquals(compactOut.tensorDigestFnv1a, paddedOut.analysis.tensorDigestFnv1a)
        assertEquals(YuvRange.FULL, ref.lastDescriptor?.yuvRange)
        assertEquals(false, ref.lastDescriptor?.mirrored)
        assertEquals(100L, ref.lastDescriptor?.timestampNs)

        assertEquals(yLead, yBuf.position())
        assertEquals(yLead + (h - 1) * yStride + w, yBuf.limit())
        assertEquals(uLead, uBuf.position())
        assertEquals(uLead + (w / 2), uBuf.limit())
        assertEquals(vLead, vBuf.position())
        assertEquals(vLead + (w / 2), vBuf.limit())
    }

    @Test
    fun `accepts interleaved chroma pixelStride 2 with exact last byte without trailing padding`() {
        val w = 4
        val h = 2
        val yVals = byteArrayOf(20, 60, 120, 180.toByte(), 30, 80, 160.toByte(), 240.toByte())
        val uVals = byteArrayOf(50, 200.toByte())
        val vVals = byteArrayOf(220.toByte(), 35)

        val compactOut = VultusFrameAdapter(ReferencePreprocessor()).process(
            buildCompactPlanarFrame(w, h, 90, 200L, yVals, uVals, vVals),
        )

        // Shared VU buffer: [V0, U0, V1, U1] -> total 4 bytes, NO trailing padding after U1.
        // V slice starts at 0..3 (length 3 = (2-1)*2 + 1).
        // U slice starts at 1..4 (length 3 = (2-1)*2 + 1).
        val sharedVu = ByteBuffer.allocateDirect(4).apply {
            put(0, vVals[0])
            put(1, uVals[0])
            put(2, vVals[1])
            put(3, uVals[1])
        }
        val vView = sharedVu.duplicate().apply { position(0); limit(3) }
        val uView = sharedVu.duplicate().apply { position(1); limit(4) }
        val yBuf = ByteBuffer.allocateDirect(yVals.size).apply { put(yVals); flip() }

        val ref = ReferencePreprocessor()
        val interleavedOut = VultusFrameAdapter(ref).process(
            RawCameraFrame(
                width = w,
                height = h,
                format = VultusFrameAdapter.YUV_420_888_FORMAT,
                rotationDegrees = 90,
                timestampNs = 200L,
                yPlane = RawPlane(yBuf, w, 1),
                uPlane = RawPlane(uView, 4, 2),
                vPlane = RawPlane(vView, 4, 2),
            ),
        )

        assertEquals(2, interleavedOut.analysis.uprightWidth)
        assertEquals(4, interleavedOut.analysis.uprightHeight)
        assertEquals(compactOut.analysis.tensorDigestFnv1a, interleavedOut.analysis.tensorDigestFnv1a)
        assertEquals(2, ref.lastDescriptor?.uPixelStride)
        assertEquals(2, ref.lastDescriptor?.vPixelStride)
    }

    @Test
    fun `distinguishes all four rotations including 0 vs 180 and 90 vs 270`() {
        val w = 4
        val h = 2
        val yVals = byteArrayOf(10, 30, 70, 130.toByte(), 190.toByte(), 210.toByte(), 230.toByte(), 250.toByte())
        val uVals = byteArrayOf(40, 210.toByte())
        val vVals = byteArrayOf(220.toByte(), 55)

        val adapter = VultusFrameAdapter(ReferencePreprocessor())
        val digests = listOf(0, 90, 180, 270).map { deg ->
            val res = adapter.process(buildCompactPlanarFrame(w, h, deg, 1L, yVals, uVals, vVals))
            if (deg == 0 || deg == 180) {
                assertEquals(4, res.analysis.uprightWidth)
                assertEquals(2, res.analysis.uprightHeight)
            } else {
                assertEquals(2, res.analysis.uprightWidth)
                assertEquals(4, res.analysis.uprightHeight)
            }
            res.analysis.tensorDigestFnv1a
        }

        assertEquals(4, digests.toSet().size)
        assertNotEquals(digests[0], digests[2])
        assertNotEquals(digests[1], digests[3])
    }

    @Test
    fun `supports partial aligned cropRect relative to non-zero original buffer position`() {
        // 8x4 frame with non-zero buffer position and distinct U/V strides, cropping [2..6) x [2..4) -> 4x2.
        val fullW = 8
        val fullH = 4
        val yFull = ByteArray(fullW * fullH) { i -> ((i * 7 + 15) and 0xFF).toByte() }
        val uFull = ByteArray((fullW / 2) * (fullH / 2)) { i -> ((i * 19 + 40) and 0xFF).toByte() }
        val vFull = ByteArray((fullW / 2) * (fullH / 2)) { i -> ((i * 23 + 170) and 0xFF).toByte() }

        val cropLeft = 2
        val cropTop = 2
        val cropW = 4
        val cropH = 2

        val yCrop = ByteArray(cropW * cropH)
        for (r in 0 until cropH) {
            for (c in 0 until cropW) {
                yCrop[r * cropW + c] = yFull[(cropTop + r) * fullW + (cropLeft + c)]
            }
        }
        val uCrop = ByteArray((cropW / 2) * (cropH / 2))
        val vCrop = ByteArray((cropW / 2) * (cropH / 2))
        for (r in 0 until cropH / 2) {
            for (c in 0 until cropW / 2) {
                val idx = (cropTop / 2 + r) * (fullW / 2) + (cropLeft / 2 + c)
                uCrop[r * (cropW / 2) + c] = uFull[idx]
                vCrop[r * (cropW / 2) + c] = vFull[idx]
            }
        }

        val compactRefOut = ReferencePreprocessor().preprocessFrame(
            FrameDescriptor(
                width = cropW,
                height = cropH,
                pixelFormat = PixelFormat.I420,
                yuvRange = YuvRange.FULL,
                rotation = Rotation.DEG_0,
                mirrored = false,
                timestampNs = 500L,
                yStride = cropW,
                uStride = cropW / 2,
                uPixelStride = 1,
                vStride = cropW / 2,
                vPixelStride = 1,
            ),
            ByteBuffer.allocateDirect(yCrop.size).apply { put(yCrop); flip() },
            ByteBuffer.allocateDirect(uCrop.size).apply { put(uCrop); flip() },
            ByteBuffer.allocateDirect(vCrop.size).apply { put(vCrop); flip() },
        )

        val yLead = 9
        val uLead = 5
        val vLead = 7
        val yStride = 10
        val uStride = 6
        val vStride = 7

        val yBuf = allocatePaddedPlane(yFull, fullW, fullH, 1, yStride, yLead, 4)
        val uBuf = allocatePaddedPlane(uFull, fullW / 2, fullH / 2, 1, uStride, uLead, 4)
        val vBuf = allocatePaddedPlane(vFull, fullW / 2, fullH / 2, 1, vStride, vLead, 4)

        val cropOut = VultusFrameAdapter(ReferencePreprocessor()).process(
            RawCameraFrame(
                width = fullW,
                height = fullH,
                format = VultusFrameAdapter.YUV_420_888_FORMAT,
                rotationDegrees = 0,
                timestampNs = 500L,
                yPlane = RawPlane(yBuf, yStride, 1),
                uPlane = RawPlane(uBuf, uStride, 1),
                vPlane = RawPlane(vBuf, vStride, 1),
                cropRect = CropWindow(cropLeft, cropTop, cropLeft + cropW, cropTop + cropH),
            ),
        )

        assertEquals(cropW, cropOut.analysis.uprightWidth)
        assertEquals(cropH, cropOut.analysis.uprightHeight)
        assertEquals(compactRefOut.tensorDigestFnv1a, cropOut.analysis.tensorDigestFnv1a)
        assertEquals(yLead, yBuf.position())
        assertEquals(uLead, uBuf.position())
        assertEquals(vLead, vBuf.position())

        // Short limit by 1 useful byte of the cropped V plane must fail cleanly.
        val exactCropEnd = vLead + (cropTop / 2) * vStride + (cropLeft / 2) + (cropW / 2)
        vBuf.limit(exactCropEnd - 1)
        val shortErr = assertThrows(FrameAdapterException::class.java) {
            VultusFrameAdapter(ReferencePreprocessor()).process(
                RawCameraFrame(
                    width = fullW,
                    height = fullH,
                    format = VultusFrameAdapter.YUV_420_888_FORMAT,
                    rotationDegrees = 0,
                    timestampNs = 500L,
                    yPlane = RawPlane(yBuf, yStride, 1),
                    uPlane = RawPlane(uBuf, uStride, 1),
                    vPlane = RawPlane(vBuf, vStride, 1),
                    cropRect = CropWindow(cropLeft, cropTop, cropLeft + cropW, cropTop + cropH),
                ),
            )
        }
        assertEquals(FrameRejectionReason.BUFFER_TOO_SHORT_FOR_CROP, shortErr.reason)
    }

    @Test
    fun `rejects invalid y pixelStride, non-direct buffer, unsupported format, odd cropRect, and sdk error`() {
        val base = buildCompactPlanarFrame(
            4, 2, 0, 1L,
            ByteArray(8) { 128.toByte() },
            ByteArray(2) { 128.toByte() },
            ByteArray(2) { 128.toByte() },
        )
        val adapter = VultusFrameAdapter(ReferencePreprocessor())

        val badYStride = assertThrows(FrameAdapterException::class.java) {
            adapter.process(base.copy(yPlane = base.yPlane.copy(pixelStride = 2)))
        }
        assertEquals(FrameRejectionReason.INVALID_Y_PIXEL_STRIDE, badYStride.reason)

        val badFormat = assertThrows(FrameAdapterException::class.java) {
            adapter.process(base.copy(format = 17))
        }
        assertEquals(FrameRejectionReason.UNSUPPORTED_FORMAT, badFormat.reason)

        val nonDirect = assertThrows(FrameAdapterException::class.java) {
            adapter.process(
                base.copy(
                    uPlane = RawPlane(ByteBuffer.wrap(ByteArray(2)), 2, 1),
                ),
            )
        }
        assertEquals(FrameRejectionReason.NON_DIRECT_BUFFER, nonDirect.reason)

        val oddCrop = assertThrows(FrameAdapterException::class.java) {
            adapter.process(base.copy(cropRect = CropWindow(1, 0, 3, 2)))
        }
        assertEquals(FrameRejectionReason.INVALID_CROP_RECT, oddCrop.reason)

        val sdkErrAdapter = VultusFrameAdapter(
            preprocessor = FramePreprocessor { _, _, _, _ ->
                throw VultusException(1001, "VLT_INVALID_FRAME", "stride inválido", "Verifique strides")
            },
        )
        val sdkErr = assertThrows(FrameAdapterException::class.java) {
            sdkErrAdapter.process(base)
        }
        assertEquals(FrameRejectionReason.SDK_ERROR, sdkErr.reason)
        assertEquals(1001, sdkErr.numericCode)
        assertTrue(sdkErr.message.contains("Verifique strides"))
    }

    private fun buildCompactPlanarFrame(
        w: Int,
        h: Int,
        rotationDegrees: Int,
        timestampNs: Long,
        yVals: ByteArray,
        uVals: ByteArray,
        vVals: ByteArray,
    ): RawCameraFrame {
        val yBuf = ByteBuffer.allocateDirect(yVals.size).apply { put(yVals); flip() }
        val uBuf = ByteBuffer.allocateDirect(uVals.size).apply { put(uVals); flip() }
        val vBuf = ByteBuffer.allocateDirect(vVals.size).apply { put(vVals); flip() }
        return RawCameraFrame(
            width = w,
            height = h,
            format = VultusFrameAdapter.YUV_420_888_FORMAT,
            rotationDegrees = rotationDegrees,
            timestampNs = timestampNs,
            yPlane = RawPlane(yBuf, w, 1),
            uPlane = RawPlane(uBuf, w / 2, 1),
            vPlane = RawPlane(vBuf, w / 2, 1),
        )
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

    /**
     * Independent pure-Kotlin YUV_420_888 upright reader used to verify exact pixel orientation
     * and buffer windowing in JVM unit tests without mocking behavior away.
     */
    private class ReferencePreprocessor : FramePreprocessor {
        var lastDescriptor: FrameDescriptor? = null

        override fun preprocessFrame(
            descriptor: FrameDescriptor,
            yBuffer: ByteBuffer,
            uBuffer: ByteBuffer?,
            vBuffer: ByteBuffer?,
        ): FrameAnalysisResult {
            lastDescriptor = descriptor
            val uBuf = requireNotNull(uBuffer)
            val vBuf = requireNotNull(vBuffer)

            val uw = if (descriptor.rotation == Rotation.DEG_90 || descriptor.rotation == Rotation.DEG_270) {
                descriptor.height
            } else {
                descriptor.width
            }
            val uh = if (descriptor.rotation == Rotation.DEG_90 || descriptor.rotation == Rotation.DEG_270) {
                descriptor.width
            } else {
                descriptor.height
            }

            var hash = -3750763034362895579L // FNV-1a 64-bit offset basis
            fun feed(b: Int) {
                hash = (hash xor (b.toLong() and 0xFFL)) * 1099511628211L
            }

            for (uy in 0 until uh) {
                for (ux in 0 until uw) {
                    val rx = if (descriptor.mirrored) uw - 1 - ux else ux
                    val (sx, sy) = when (descriptor.rotation) {
                        Rotation.DEG_0 -> rx to uy
                        Rotation.DEG_90 -> uy to (descriptor.height - 1 - rx)
                        Rotation.DEG_180 -> (descriptor.width - 1 - rx) to (descriptor.height - 1 - uy)
                        Rotation.DEG_270 -> (descriptor.width - 1 - uy) to rx
                    }
                    val y = yBuffer.get(yBuffer.position() + sy * descriptor.yStride + sx).toInt() and 0xFF
                    val u = uBuf.get(
                        uBuf.position() + (sy / 2) * descriptor.uStride + (sx / 2) * descriptor.uPixelStride,
                    ).toInt() and 0xFF
                    val v = vBuf.get(
                        vBuf.position() + (sy / 2) * descriptor.vStride + (sx / 2) * descriptor.vPixelStride,
                    ).toInt() and 0xFF
                    feed(y)
                    feed(u)
                    feed(v)
                }
            }

            return FrameAnalysisResult(
                uprightWidth = uw,
                uprightHeight = uh,
                tensorLen = uw * uh * 3,
                tensorDigestFnv1a = hash,
                facesDetected = 0,
                topBoxX = 0f,
                topBoxY = 0f,
                topBoxW = 0f,
                topBoxH = 0f,
                topConfidence = 0f,
                embedding = null,
                embeddingDigestFnv1a = 0L,
            )
        }
    }
}
