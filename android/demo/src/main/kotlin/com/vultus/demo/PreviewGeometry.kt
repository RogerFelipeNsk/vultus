package com.vultus.demo

/**
 * Axis-aligned bounding box in upright real-scene pixel coordinates (`[0, W_u] x [0, H_u]`).
 */
data class UprightBox(
    val x: Float,
    val y: Float,
    val width: Float,
    val height: Float,
)

/**
 * Projected rectangle inside the preview viewport coordinate space.
 */
data class PreviewRect(
    val left: Float,
    val top: Float,
    val right: Float,
    val bottom: Float,
) {
    val width: Float get() = right - left
    val height: Float get() = bottom - top
    val centerX: Float get() = (left + right) * 0.5f
    val centerY: Float get() = (top + bottom) * 0.5f
    val isEmpty: Boolean get() = width <= 0f || height <= 0f

    companion object {
        val EMPTY = PreviewRect(0f, 0f, 0f, 0f)
    }
}

/**
 * Pure coordinate transforms separating sensor rotation normalization, `cropRect` alignment,
 * `aspectFill` (`PreviewView.ScaleType.FILL_CENTER`) scaling, and single horizontal front-camera
 * mirroring (`docs/specs/frame-pipeline.md` §2.3).
 */
object PreviewGeometry {
    /**
     * Normalizes an arbitrary sensor `cropRect` (possibly odd from CameraX `ViewPort`) to even
     * YUV 4:2:0 boundaries clamped inside `[0, frameWidth] x [0, frameHeight]`.
     *
     * Always expands outward to even coordinates so no valid region of the `ViewPort` is lost,
     * falling back to the full frame if the resulting region is degenerate.
     */
    fun alignCropForYuv420(
        rawCrop: CropWindow,
        frameWidth: Int,
        frameHeight: Int,
    ): CropWindow {
        if (frameWidth <= 0 || frameHeight <= 0 || frameWidth % 2 != 0 || frameHeight % 2 != 0) {
            return rawCrop
        }
        val clampedLeft = rawCrop.left.coerceIn(0, frameWidth)
        val clampedTop = rawCrop.top.coerceIn(0, frameHeight)
        val clampedRight = rawCrop.right.coerceIn(0, frameWidth)
        val clampedBottom = rawCrop.bottom.coerceIn(0, frameHeight)

        if (clampedRight <= clampedLeft || clampedBottom <= clampedTop) {
            return CropWindow(0, 0, frameWidth, frameHeight)
        }

        val evenLeft = clampedLeft and 1.inv()
        val evenTop = clampedTop and 1.inv()
        val evenRight = ((clampedRight + 1) and 1.inv()).coerceAtMost(frameWidth)
        val evenBottom = ((clampedBottom + 1) and 1.inv()).coerceAtMost(frameHeight)

        return if (evenRight - evenLeft >= 2 && evenBottom - evenTop >= 2) {
            CropWindow(evenLeft, evenTop, evenRight, evenBottom)
        } else {
            CropWindow(0, 0, frameWidth, frameHeight)
        }
    }

    /**
     * Maps a sensor-space [CropWindow] inside `[0, sensorWidth] x [0, sensorHeight]` into upright
     * full-sensor coordinates after applying clockwise [rotationDegrees] (`0/90/180/270`).
     */
    fun rotateSensorCropToUpright(
        crop: CropWindow,
        sensorWidth: Int,
        sensorHeight: Int,
        rotationDegrees: Int,
    ): UprightBox {
        val norm = normalizeRotationDegrees(rotationDegrees)
        val sw = sensorWidth.toFloat()
        val sh = sensorHeight.toFloat()
        val l = crop.left.toFloat()
        val t = crop.top.toFloat()
        val r = crop.right.toFloat()
        val b = crop.bottom.toFloat()
        return when (norm) {
            90 -> UprightBox(
                x = sh - b,
                y = l,
                width = b - t,
                height = r - l,
            )
            180 -> UprightBox(
                x = sw - r,
                y = sh - b,
                width = r - l,
                height = b - t,
            )
            270 -> UprightBox(
                x = t,
                y = sw - r,
                width = b - t,
                height = r - l,
            )
            else -> UprightBox(
                x = l,
                y = t,
                width = r - l,
                height = b - t,
            )
        }
    }

    /**
     * Maps an SDK detection bounding box (in upright real-scene pixel coordinates `[0, uprightWidth] x [0, uprightHeight]`)
     * directly into `PreviewView` bounds configured with `FILL_CENTER` (`aspectFill`).
     *
     * Horizontal mirroring is applied **at most once** when [isPreviewMirrored] is `true`
     * (`x' = max(0, W_u - (x + w))`), matching `display_mirrored_bbox` in `docs/specs/frame-pipeline.md`.
     */
    fun sdkBboxToPreviewRect(
        bbox: UprightBox,
        uprightWidth: Float,
        uprightHeight: Float,
        previewWidth: Float,
        previewHeight: Float,
        isPreviewMirrored: Boolean,
    ): PreviewRect {
        if (uprightWidth <= 0f || uprightHeight <= 0f ||
            previewWidth <= 0f || previewHeight <= 0f ||
            bbox.width <= 0f || bbox.height <= 0f
        ) {
            return PreviewRect.EMPTY
        }

        val uprightX = if (isPreviewMirrored) {
            (uprightWidth - (bbox.x + bbox.width)).coerceAtLeast(0f)
        } else {
            bbox.x.coerceAtLeast(0f)
        }
        val uprightY = bbox.y.coerceAtLeast(0f)

        val scale = maxOf(previewWidth / uprightWidth, previewHeight / uprightHeight)
        val scaledWidth = uprightWidth * scale
        val scaledHeight = uprightHeight * scale
        val offsetX = (previewWidth - scaledWidth) * 0.5f
        val offsetY = (previewHeight - scaledHeight) * 0.5f

        val left = offsetX + uprightX * scale
        val top = offsetY + uprightY * scale
        return PreviewRect(
            left = left,
            top = top,
            right = left + bbox.width * scale,
            bottom = top + bbox.height * scale,
        )
    }

    /**
     * Maps an SDK detection bounding box returned for [analyzedCrop] (upright `[0, analyzedUprightW] x [0, analyzedUprightH]`)
     * into the `PreviewView` viewport displaying [previewCrop] (typically the CameraX `ViewPort` crop
     * or full sensor frame) with clockwise [rotationDegrees], `FILL_CENTER` (`aspectFill`), and
     * single horizontal front-camera mirroring.
     */
    fun sdkBboxToPreviewRect(
        bbox: UprightBox,
        sensorWidth: Int,
        sensorHeight: Int,
        rotationDegrees: Int,
        analyzedCrop: CropWindow,
        previewCrop: CropWindow,
        previewWidth: Float,
        previewHeight: Float,
        isPreviewMirrored: Boolean,
    ): PreviewRect {
        if (sensorWidth <= 0 || sensorHeight <= 0 || bbox.width <= 0f || bbox.height <= 0f) {
            return PreviewRect.EMPTY
        }
        if (analyzedCrop == previewCrop) {
            val analyzedUpright = rotateSensorCropToUpright(
                crop = analyzedCrop,
                sensorWidth = sensorWidth,
                sensorHeight = sensorHeight,
                rotationDegrees = rotationDegrees,
            )
            return sdkBboxToPreviewRect(
                bbox = bbox,
                uprightWidth = analyzedUpright.width,
                uprightHeight = analyzedUpright.height,
                previewWidth = previewWidth,
                previewHeight = previewHeight,
                isPreviewMirrored = isPreviewMirrored,
            )
        }

        val analyzedUpright = rotateSensorCropToUpright(
            crop = analyzedCrop,
            sensorWidth = sensorWidth,
            sensorHeight = sensorHeight,
            rotationDegrees = rotationDegrees,
        )
        val previewUpright = rotateSensorCropToUpright(
            crop = previewCrop,
            sensorWidth = sensorWidth,
            sensorHeight = sensorHeight,
            rotationDegrees = rotationDegrees,
        )

        val translated = UprightBox(
            x = (analyzedUpright.x + bbox.x) - previewUpright.x,
            y = (analyzedUpright.y + bbox.y) - previewUpright.y,
            width = bbox.width,
            height = bbox.height,
        )
        return sdkBboxToPreviewRect(
            bbox = translated,
            uprightWidth = previewUpright.width,
            uprightHeight = previewUpright.height,
            previewWidth = previewWidth,
            previewHeight = previewHeight,
            isPreviewMirrored = isPreviewMirrored,
        )
    }

    fun normalizeRotationDegrees(degrees: Int): Int = ((degrees % 360) + 360) % 360
}
