package com.vultus.demo.ui

import android.content.Context
import android.graphics.Canvas
import android.graphics.Color
import android.graphics.Paint
import android.graphics.RectF
import android.util.TypedValue
import android.view.View
import com.vultus.demo.CropWindow
import com.vultus.demo.PreviewGeometry
import com.vultus.demo.UprightBox
import java.util.Locale

/**
 * Transparent overlay drawing at most the highest-confidence BlazeFace bounding box mapped from
 * SDK upright coordinates to `PreviewView` (`FILL_CENTER`, mirrored once) (`AC2`, `AC3`).
 *
 * Clears immediately when `box == null`, when no face is detected, on error, or on capture stop.
 */
class FaceOverlayView(context: Context) : View(context) {
    private val strokePaint = Paint(Paint.ANTI_ALIAS_FLAG).apply {
        style = Paint.Style.STROKE
        strokeWidth = dp(2.5f)
        color = Color.parseColor("#38D69E")
    }

    private val badgeBgPaint = Paint(Paint.ANTI_ALIAS_FLAG).apply {
        style = Paint.Style.FILL
        color = Color.parseColor("#38D69E")
    }

    private val badgeTextPaint = Paint(Paint.ANTI_ALIAS_FLAG).apply {
        color = Color.parseColor("#06130E")
        textSize = sp(12f)
        isFakeBoldText = true
    }

    private val boxRect = RectF()
    private val badgeRect = RectF()

    private var topBox: UprightBox? = null
    private var confidence: Float? = null
    private var sensorWidth: Int = 0
    private var sensorHeight: Int = 0
    private var rotationDegrees: Int = 0
    private var analyzedCrop: CropWindow? = null
    private var previewCrop: CropWindow? = null
    private var isPreviewMirrored: Boolean = true

    init {
        importantForAccessibility = IMPORTANT_FOR_ACCESSIBILITY_NO
    }

    fun updateDetection(
        box: UprightBox?,
        confidence: Float?,
        sensorWidth: Int,
        sensorHeight: Int,
        rotationDegrees: Int,
        analyzedCrop: CropWindow?,
        previewCrop: CropWindow?,
        isPreviewMirrored: Boolean = true,
    ) {
        this.topBox = box
        this.confidence = confidence
        this.sensorWidth = sensorWidth
        this.sensorHeight = sensorHeight
        this.rotationDegrees = rotationDegrees
        this.analyzedCrop = analyzedCrop
        this.previewCrop = previewCrop
        this.isPreviewMirrored = isPreviewMirrored
        invalidate()
    }

    fun clear() {
        if (topBox != null || confidence != null) {
            topBox = null
            confidence = null
            invalidate()
        }
    }

    override fun onDraw(canvas: Canvas) {
        super.onDraw(canvas)
        val box = topBox ?: return
        val aCrop = analyzedCrop ?: return
        val pCrop = previewCrop ?: aCrop
        if (width <= 0 || height <= 0 || sensorWidth <= 0 || sensorHeight <= 0) {
            return
        }

        val mapped = PreviewGeometry.sdkBboxToPreviewRect(
            bbox = box,
            sensorWidth = sensorWidth,
            sensorHeight = sensorHeight,
            rotationDegrees = rotationDegrees,
            analyzedCrop = aCrop,
            previewCrop = pCrop,
            previewWidth = width.toFloat(),
            previewHeight = height.toFloat(),
            isPreviewMirrored = isPreviewMirrored,
        )
        if (mapped.isEmpty) {
            return
        }

        boxRect.set(mapped.left, mapped.top, mapped.right, mapped.bottom)
        val cornerRadius = dp(10f)
        canvas.drawRoundRect(boxRect, cornerRadius, cornerRadius, strokePaint)

        val conf = confidence
        if (conf != null) {
            val label = String.format(Locale.US, "Face %.0f%%", conf * 100f)
            val textWidth = badgeTextPaint.measureText(label)
            val padH = dp(6f)
            val padV = dp(3f)
            val fm = badgeTextPaint.fontMetrics
            val textHeight = fm.descent - fm.ascent
            val pillW = textWidth + padH * 2f
            val pillH = textHeight + padV * 2f

            val pillLeft = mapped.left.coerceIn(dp(4f), (width - pillW - dp(4f)).coerceAtLeast(dp(4f)))
            val pillTop = if (mapped.top - pillH - dp(4f) >= dp(4f)) {
                mapped.top - pillH - dp(4f)
            } else {
                (mapped.top + dp(4f)).coerceAtMost((height - pillH - dp(4f)).coerceAtLeast(dp(4f)))
            }

            badgeRect.set(pillLeft, pillTop, pillLeft + pillW, pillTop + pillH)
            canvas.drawRoundRect(badgeRect, dp(4f), dp(4f), badgeBgPaint)
            val baseline = pillTop + padV - fm.ascent
            canvas.drawText(label, pillLeft + padH, baseline, badgeTextPaint)
        }
    }

    private fun dp(value: Float): Float = value * resources.displayMetrics.density

    private fun sp(value: Float): Float = TypedValue.applyDimension(
        TypedValue.COMPLEX_UNIT_SP,
        value,
        resources.displayMetrics,
    )
}
