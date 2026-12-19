package com.vultus.demo

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test
import kotlin.math.abs

class PreviewGeometryTest {
    @Test
    fun `maps off-center face across four rotations and aspectFill ratios matching independent reference`() {
        val sensorW = 640
        val sensorH = 480
        val previewVariants = listOf(
            360f to 640f, // portrait 9:16 (crops width in landscape or height in portrait)
            640f to 360f, // landscape 16:9
            400f to 400f, // square 1:1
        )

        // Asymmetric off-center box in sensor pixel space [420..540) x [60..200)
        val sensorBoxLeft = 420f
        val sensorBoxTop = 60f
        val sensorBoxRight = 540f
        val sensorBoxBottom = 200f

        for (deg in listOf(0, 90, 180, 270)) {
            val uprightBox = sensorRectToUprightRef(
                sensorBoxLeft,
                sensorBoxTop,
                sensorBoxRight,
                sensorBoxBottom,
                sensorW,
                sensorH,
                deg,
            )
            val (uw, uh) = if (deg == 90 || deg == 270) {
                sensorH.toFloat() to sensorW.toFloat()
            } else {
                sensorW.toFloat() to sensorH.toFloat()
            }

            for ((pw, ph) in previewVariants) {
                for (mirrored in listOf(false, true)) {
                    val actual = PreviewGeometry.sdkBboxToPreviewRect(
                        bbox = uprightBox,
                        uprightWidth = uw,
                        uprightHeight = uh,
                        previewWidth = pw,
                        previewHeight = ph,
                        isPreviewMirrored = mirrored,
                    )
                    val expected = independentPreviewMap(
                        box = uprightBox,
                        uprightW = uw,
                        uprightH = uh,
                        previewW = pw,
                        previewH = ph,
                        mirrored = mirrored,
                    )
                    assertEquals(expected.left, actual.left, 1e-3f)
                    assertEquals(expected.top, actual.top, 1e-3f)
                    assertEquals(expected.right, actual.right, 1e-3f)
                    assertEquals(expected.bottom, actual.bottom, 1e-3f)
                }

                // Verify mirroring moves the off-center box across the vertical center axis once.
                val unmirrored = PreviewGeometry.sdkBboxToPreviewRect(
                    bbox = uprightBox,
                    uprightWidth = uw,
                    uprightHeight = uh,
                    previewWidth = pw,
                    previewHeight = ph,
                    isPreviewMirrored = false,
                )
                val mirroredOnce = PreviewGeometry.sdkBboxToPreviewRect(
                    bbox = uprightBox,
                    uprightWidth = uw,
                    uprightHeight = uh,
                    previewWidth = pw,
                    previewHeight = ph,
                    isPreviewMirrored = true,
                )
                assertTrue(
                    "mirrored centerX must reflect around preview center ($pw/2) for deg=$deg",
                    abs((unmirrored.centerX + mirroredOnce.centerX) - pw) < 1e-2f,
                )
            }
        }
    }

    @Test
    fun `aligns odd ViewPort cropRect to even YUV 420 bounds and maps accurately across all rotations`() {
        val sensorW = 640
        val sensorH = 480
        // Odd origin (3, 65) and odd dimensions (635 x 351) as can happen from ViewPort aspect crop.
        val rawViewPortCrop = CropWindow(left = 3, top = 65, right = 638, bottom = 416)
        val evenCrop = PreviewGeometry.alignCropForYuv420(rawViewPortCrop, sensorW, sensorH)

        assertEquals(0, evenCrop.left % 2)
        assertEquals(0, evenCrop.top % 2)
        assertEquals(0, evenCrop.width % 2)
        assertEquals(0, evenCrop.height % 2)
        assertTrue(evenCrop.left <= rawViewPortCrop.left && evenCrop.top <= rawViewPortCrop.top)
        assertTrue(evenCrop.right >= rawViewPortCrop.right && evenCrop.bottom >= rawViewPortCrop.bottom)
        assertEquals(CropWindow(2, 64, 638, 416), evenCrop)

        // Face inside the ViewPort in sensor space: [100..220) x [140..280)
        val faceSensorL = 100f
        val faceSensorT = 140f
        val faceSensorR = 220f
        val faceSensorB = 280f

        for (deg in listOf(0, 90, 180, 270)) {
            val fullFace = sensorRectToUprightRef(faceSensorL, faceSensorT, faceSensorR, faceSensorB, sensorW, sensorH, deg)
            val evenOrigin = PreviewGeometry.rotateSensorCropToUpright(evenCrop, sensorW, sensorH, deg)
            val sdkBboxRelativeToEvenCrop = UprightBox(
                x = fullFace.x - evenOrigin.x,
                y = fullFace.y - evenOrigin.y,
                width = fullFace.width,
                height = fullFace.height,
            )

            val mapped = PreviewGeometry.sdkBboxToPreviewRect(
                bbox = sdkBboxRelativeToEvenCrop,
                sensorWidth = sensorW,
                sensorHeight = sensorH,
                rotationDegrees = deg,
                analyzedCrop = evenCrop,
                previewCrop = rawViewPortCrop,
                previewWidth = 360f,
                previewHeight = 640f,
                isPreviewMirrored = true,
            )

            val rawOrigin = PreviewGeometry.rotateSensorCropToUpright(rawViewPortCrop, sensorW, sensorH, deg)
            val faceInRawViewPort = UprightBox(
                x = fullFace.x - rawOrigin.x,
                y = fullFace.y - rawOrigin.y,
                width = fullFace.width,
                height = fullFace.height,
            )
            val expected = independentPreviewMap(
                box = faceInRawViewPort,
                uprightW = rawOrigin.width,
                uprightH = rawOrigin.height,
                previewW = 360f,
                previewH = 640f,
                mirrored = true,
            )

            assertEquals(expected.left, mapped.left, 1e-3f)
            assertEquals(expected.top, mapped.top, 1e-3f)
            assertEquals(expected.right, mapped.right, 1e-3f)
            assertEquals(expected.bottom, mapped.bottom, 1e-3f)
        }
    }

    @Test
    fun `returns empty rect on zero or invalid dimensions`() {
        val empty = PreviewGeometry.sdkBboxToPreviewRect(
            bbox = UprightBox(10f, 10f, 0f, 20f),
            uprightWidth = 480f,
            uprightHeight = 640f,
            previewWidth = 300f,
            previewHeight = 400f,
            isPreviewMirrored = true,
        )
        assertTrue(empty.isEmpty)
        assertFalse(PreviewRect(1f, 2f, 11f, 12f).isEmpty)
    }

    private fun sensorRectToUprightRef(
        l: Float,
        t: Float,
        r: Float,
        b: Float,
        sw: Int,
        sh: Int,
        deg: Int,
    ): UprightBox = when (deg) {
        90 -> UprightBox(sh - b, l, b - t, r - l)
        180 -> UprightBox(sw - r, sh - b, r - l, b - t)
        270 -> UprightBox(t, sw - r, b - t, r - l)
        else -> UprightBox(l, t, r - l, b - t)
    }

    private fun independentPreviewMap(
        box: UprightBox,
        uprightW: Float,
        uprightH: Float,
        previewW: Float,
        previewH: Float,
        mirrored: Boolean,
    ): PreviewRect {
        val x = if (mirrored) maxOf(0f, uprightW - (box.x + box.width)) else maxOf(0f, box.x)
        val y = maxOf(0f, box.y)
        val scale = maxOf(previewW / uprightW, previewH / uprightH)
        val ox = (previewW - uprightW * scale) * 0.5f
        val oy = (previewH - uprightH * scale) * 0.5f
        val left = ox + x * scale
        val top = oy + y * scale
        return PreviewRect(left, top, left + box.width * scale, top + box.height * scale)
    }
}
