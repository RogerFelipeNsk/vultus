package com.vultus.demo.autocapture

import com.vultus.demo.UprightBox
import com.vultus.sdk.CaptureIssue
import com.vultus.sdk.CaptureObservation
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertThrows
import org.junit.Assert.assertTrue
import org.junit.Test

class FramingHeuristicTest {
    // Dyadic limits so that values exactly at a limit are representable without rounding.
    private val exact = FramingConfig(
        edgeMarginRatio = 0.0625,
        maxCenterOffsetX = 0.125,
        maxCenterOffsetY = 0.25,
        minFaceWidthRatio = 0.25,
        maxFaceWidthRatio = 0.75,
    )
    private val heuristic = FramingHeuristic(exact)
    private val size = 1024

    private fun single(result: FramingResult): CaptureObservation.SingleFace =
        result.observation as? CaptureObservation.SingleFace
            ?: throw AssertionError("expected SingleFace, got ${result.observation}")

    private fun centered(width: Float): FramingResult {
        val x = (size - width) / 2f
        return heuristic.evaluate(1, UprightBox(x, x, width, width), size, size)
    }

    @Test
    fun `face count maps to absence and multiple faces regardless of box`() {
        assertEquals(CaptureObservation.NoFace, heuristic.evaluate(0, null, size, size).observation)
        assertEquals(
            CaptureObservation.MultipleFaces,
            heuristic.evaluate(2, UprightBox(256f, 256f, 512f, 512f), size, size).observation,
        )
    }

    @Test
    fun `ideal framing has no issues and full framing score`() {
        val face = single(centered(512f))
        assertEquals(emptyList<CaptureIssue>(), face.assessment.issues)
        assertEquals(1.0f, face.assessment.score, 0f)
    }

    @Test
    fun `width ratio limits are inclusive and one pixel beyond gives directional distance issue`() {
        val atMin = centered(256f)
        assertEquals(emptyList<CaptureIssue>(), single(atMin).assessment.issues)
        assertEquals(0.0f, single(atMin).assessment.score, 0f)

        val tooFar = centered(255f)
        assertEquals(listOf(CaptureIssue.INADEQUATE_DISTANCE), single(tooFar).assessment.issues)
        assertEquals(setOf(FramingHint.MOVE_CLOSER), tooFar.hints)

        assertEquals(emptyList<CaptureIssue>(), single(centered(768f)).assessment.issues)
        val tooClose = centered(770f)
        assertEquals(listOf(CaptureIssue.INADEQUATE_DISTANCE), single(tooClose).assessment.issues)
        assertEquals(setOf(FramingHint.MOVE_AWAY), tooClose.hints)
    }

    @Test
    fun `center offset limit is inclusive in both axes`() {
        // Center x exactly 0.5 + 0.125 = 0.625.
        val atLimit = heuristic.evaluate(1, UprightBox(384f, 256f, 512f, 512f), size, size)
        assertEquals(emptyList<CaptureIssue>(), single(atLimit).assessment.issues)
        assertEquals(0.0f, single(atLimit).assessment.score, 0f)

        val beyond = heuristic.evaluate(1, UprightBox(385f, 256f, 512f, 512f), size, size)
        assertEquals(listOf(CaptureIssue.FACE_OUT_OF_FRAME), single(beyond).assessment.issues)
        assertEquals(setOf(FramingHint.CENTER_FACE), beyond.hints)

        // Center y exactly 0.5 + 0.25 = 0.75 needs a smaller box to stay inside the margin.
        val yAtLimit = heuristic.evaluate(1, UprightBox(384f, 640f, 256f, 256f), size, size)
        assertEquals(emptyList<CaptureIssue>(), single(yAtLimit).assessment.issues)
        val yBeyond = heuristic.evaluate(1, UprightBox(384f, 641f, 256f, 256f), size, size)
        assertEquals(listOf(CaptureIssue.FACE_OUT_OF_FRAME), single(yBeyond).assessment.issues)
    }

    @Test
    fun `edge margin is inclusive and clipping blocks even when centered`() {
        val wideOffsets = FramingHeuristic(exact.copy(maxCenterOffsetX = 0.5, maxCenterOffsetY = 0.5))
        // left exactly 64 / 1024 = 0.0625.
        val atMargin = wideOffsets.evaluate(1, UprightBox(64f, 384f, 256f, 256f), size, size)
        assertEquals(emptyList<CaptureIssue>(), single(atMargin).assessment.issues)
        val inside = wideOffsets.evaluate(1, UprightBox(63f, 384f, 256f, 256f), size, size)
        assertEquals(listOf(CaptureIssue.FACE_OUT_OF_FRAME), single(inside).assessment.issues)

        // Box larger than the frame on the top edge, centered horizontally.
        val clipped = heuristic.evaluate(1, UprightBox(256f, -10f, 512f, 512f), size, size)
        assertTrue(CaptureIssue.FACE_OUT_OF_FRAME in single(clipped).assessment.issues)
    }

    @Test
    fun `both issues are reported together in stable order`() {
        val result = heuristic.evaluate(1, UprightBox(10f, 10f, 100f, 100f), size, size)
        assertEquals(
            listOf(CaptureIssue.FACE_OUT_OF_FRAME, CaptureIssue.INADEQUATE_DISTANCE),
            single(result).assessment.issues,
        )
        assertEquals(setOf(FramingHint.CENTER_FACE, FramingHint.MOVE_CLOSER), result.hints)
    }

    @Test
    fun `missing or invalid detector values produce no observation`() {
        val invalid = listOf(
            heuristic.evaluate(1, null, size, size),
            heuristic.evaluate(1, UprightBox(Float.NaN, 10f, 100f, 100f), size, size),
            heuristic.evaluate(1, UprightBox(10f, 10f, Float.POSITIVE_INFINITY, 100f), size, size),
            heuristic.evaluate(1, UprightBox(10f, 10f, 0f, 100f), size, size),
            heuristic.evaluate(1, UprightBox(10f, 10f, 100f, -1f), size, size),
            heuristic.evaluate(1, UprightBox(2000f, 2000f, 10f, 10f), size, size),
            heuristic.evaluate(1, UprightBox(10f, 10f, 100f, 100f), 0, size),
            heuristic.evaluate(-1, null, size, size),
        )
        for (result in invalid) {
            assertNull(result.observation)
            assertEquals(emptySet<FramingHint>(), result.hints)
        }
    }

    @Test
    fun `default demo limits are valid and invalid limits are rejected`() {
        val defaults = FramingConfig()
        assertEquals(0.25, defaults.minFaceWidthRatio, 0.0)
        assertThrows(IllegalArgumentException::class.java) { FramingConfig(minFaceWidthRatio = 0.8, maxFaceWidthRatio = 0.7) }
        assertThrows(IllegalArgumentException::class.java) { FramingConfig(maxCenterOffsetX = 0.0) }
        assertThrows(IllegalArgumentException::class.java) { FramingConfig(edgeMarginRatio = -0.1) }
        assertThrows(IllegalArgumentException::class.java) { FramingConfig(maxFaceWidthRatio = 1.5) }
    }
}
