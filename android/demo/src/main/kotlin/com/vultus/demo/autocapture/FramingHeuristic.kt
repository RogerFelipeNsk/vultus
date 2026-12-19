package com.vultus.demo.autocapture

import com.vultus.demo.UprightBox
import com.vultus.sdk.CaptureIssue
import com.vultus.sdk.CaptureObservation
import com.vultus.sdk.QualityAssessment
import kotlin.math.abs
import kotlin.math.max

/**
 * Limits of the **experimental, demo-only** framing heuristic (T16).
 *
 * These are not product thresholds and say nothing about facial quality. All ratios are fractions
 * of the upright analyzed frame. Every comparison is inclusive: a value exactly at a limit passes.
 *
 * @property edgeMarginRatio minimum gap between the face box and each frame edge.
 * @property maxCenterOffsetX maximum `|centerX - 0.5|` of the face box.
 * @property maxCenterOffsetY maximum `|centerY - 0.5|` of the face box.
 * @property minFaceWidthRatio minimum `boxWidth / frameWidth` ("aproxime-se" below it).
 * @property maxFaceWidthRatio maximum `boxWidth / frameWidth` ("afaste-se" above it).
 */
data class FramingConfig(
    val edgeMarginRatio: Double = 0.02,
    val maxCenterOffsetX: Double = 0.15,
    val maxCenterOffsetY: Double = 0.20,
    val minFaceWidthRatio: Double = 0.25,
    val maxFaceWidthRatio: Double = 0.70,
) {
    init {
        require(edgeMarginRatio in 0.0..0.25) { "edgeMarginRatio fora de [0, 0.25]" }
        require(maxCenterOffsetX > 0.0 && maxCenterOffsetX <= 0.5) { "maxCenterOffsetX fora de (0, 0.5]" }
        require(maxCenterOffsetY > 0.0 && maxCenterOffsetY <= 0.5) { "maxCenterOffsetY fora de (0, 0.5]" }
        require(minFaceWidthRatio > 0.0 && minFaceWidthRatio < maxFaceWidthRatio && maxFaceWidthRatio <= 1.0) {
            "faixa de largura inválida"
        }
    }
}

/** Direction-specific hints the core issue codes do not carry. */
enum class FramingHint {
    CENTER_FACE,
    MOVE_CLOSER,
    MOVE_AWAY,
}

/**
 * Heuristic output. [observation] is `null` when the detector output cannot be evaluated;
 * the caller must then advance time only, so no frame is ever selected without an assessment.
 */
data class FramingResult(
    val observation: CaptureObservation?,
    val hints: Set<FramingHint> = emptySet(),
)

/**
 * Transparent geometric mapping from BlazeFace detector output to a typed observation.
 *
 * - 0 faces → [CaptureObservation.NoFace]; more than 1 → [CaptureObservation.MultipleFaces].
 * - 1 face → [CaptureObservation.SingleFace] with:
 *   - [CaptureIssue.FACE_OUT_OF_FRAME] if the box crosses the edge margin or its center is off
 *     by more than the configured offset;
 *   - [CaptureIssue.INADEQUATE_DISTANCE] if the width ratio is outside the configured range;
 *   - a **framing score** `1 - max(dx/maxX, dy/maxY, sizeDeviation)` clamped to `[0, 1]`,
 *     where `sizeDeviation` is the distance of the width ratio from the middle of the range,
 *     relative to half the range. The score is `0` exactly at a limit and `1` at the ideal.
 *
 * Detector confidence is never read. Lighting, motion, eyes, pose and glare are **not** evaluated
 * and never reported; the native quality gate only sees framing and distance.
 */
class FramingHeuristic(private val config: FramingConfig = FramingConfig()) {
    fun evaluate(
        facesDetected: Int,
        box: UprightBox?,
        uprightWidth: Int,
        uprightHeight: Int,
    ): FramingResult {
        if (facesDetected < 0 || uprightWidth <= 0 || uprightHeight <= 0) return UNAVAILABLE
        if (facesDetected == 0) return FramingResult(CaptureObservation.NoFace)
        if (facesDetected > 1) return FramingResult(CaptureObservation.MultipleFaces)
        if (box == null) return UNAVAILABLE
        val values = floatArrayOf(box.x, box.y, box.width, box.height)
        if (values.any { !it.isFinite() } || box.width <= 0f || box.height <= 0f) return UNAVAILABLE

        val w = uprightWidth.toDouble()
        val h = uprightHeight.toDouble()
        val left = box.x / w
        val top = box.y / h
        val right = (box.x + box.width) / w
        val bottom = (box.y + box.height) / h
        if (right <= 0.0 || bottom <= 0.0 || left >= 1.0 || top >= 1.0) return UNAVAILABLE

        val issues = mutableListOf<CaptureIssue>()
        val hints = mutableSetOf<FramingHint>()

        val dx = abs((left + right) / 2.0 - 0.5)
        val dy = abs((top + bottom) / 2.0 - 0.5)
        val margin = config.edgeMarginRatio
        val outsideMargin = left < margin || top < margin || right > 1.0 - margin || bottom > 1.0 - margin
        if (outsideMargin || dx > config.maxCenterOffsetX || dy > config.maxCenterOffsetY) {
            issues += CaptureIssue.FACE_OUT_OF_FRAME
            hints += FramingHint.CENTER_FACE
        }

        val widthRatio = right - left
        when {
            widthRatio < config.minFaceWidthRatio -> hints += FramingHint.MOVE_CLOSER
            widthRatio > config.maxFaceWidthRatio -> hints += FramingHint.MOVE_AWAY
        }
        if (FramingHint.MOVE_CLOSER in hints || FramingHint.MOVE_AWAY in hints) {
            issues += CaptureIssue.INADEQUATE_DISTANCE
        }

        val mid = (config.minFaceWidthRatio + config.maxFaceWidthRatio) / 2.0
        val halfRange = (config.maxFaceWidthRatio - config.minFaceWidthRatio) / 2.0
        val deviation = max(
            max(dx / config.maxCenterOffsetX, dy / config.maxCenterOffsetY),
            abs(widthRatio - mid) / halfRange,
        )
        val score = (1.0 - deviation).coerceIn(0.0, 1.0).toFloat()
        return FramingResult(
            observation = CaptureObservation.SingleFace(QualityAssessment(score, issues)),
            hints = hints,
        )
    }

    private companion object {
        val UNAVAILABLE = FramingResult(observation = null)
    }
}
