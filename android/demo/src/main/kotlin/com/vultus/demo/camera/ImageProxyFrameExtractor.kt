package com.vultus.demo.camera

import androidx.camera.core.ImageProxy
import com.vultus.demo.CropWindow
import com.vultus.demo.FrameAdapterException
import com.vultus.demo.FrameRejectionReason
import com.vultus.demo.PreviewGeometry
import com.vultus.demo.RawCameraFrame
import com.vultus.demo.RawPlane

/**
 * Thin Android-only mapper converting a live CameraX [ImageProxy] into a pure-JVM [RawCameraFrame].
 *
 * Must be invoked strictly inside `CaptureSessionController.analyzeCloseable` before `finally`
 * closes `imageProxy`. Preserves exact plane order `Y`, `U`, `V`, independent `rowStride` and
 * `pixelStride`, `ByteBuffer` `[position, limit)` cursors, `cropRect` (aligned to even YUV 4:2:0
 * bounds when CameraX `ViewPort` yields odd coordinates while retaining `previewCropRect` for exact
 * overlay alignment), `rotationDegrees`, and monotonic `timestamp`.
 */
object ImageProxyFrameExtractor {
    @Throws(FrameAdapterException::class)
    fun extract(imageProxy: ImageProxy): RawCameraFrame {
        val planes = imageProxy.planes
        if (planes.size != 3) {
            throw FrameAdapterException(
                reason = FrameRejectionReason.INVALID_PLANE_COUNT,
                numericCode = 1001,
                codeStr = "VLT_INVALID_FRAME",
                message = "Esperados 3 planos Y/U/V, recebidos ${planes.size}.",
            )
        }
        val crop = imageProxy.cropRect
        val rawCrop = CropWindow(
            left = crop.left,
            top = crop.top,
            right = crop.right,
            bottom = crop.bottom,
        )
        val alignedCrop = PreviewGeometry.alignCropForYuv420(
            rawCrop = rawCrop,
            frameWidth = imageProxy.width,
            frameHeight = imageProxy.height,
        )
        return RawCameraFrame(
            width = imageProxy.width,
            height = imageProxy.height,
            format = imageProxy.format,
            rotationDegrees = imageProxy.imageInfo.rotationDegrees,
            timestampNs = imageProxy.imageInfo.timestamp,
            yPlane = RawPlane(
                buffer = planes[0].buffer,
                rowStride = planes[0].rowStride,
                pixelStride = planes[0].pixelStride,
            ),
            uPlane = RawPlane(
                buffer = planes[1].buffer,
                rowStride = planes[1].rowStride,
                pixelStride = planes[1].pixelStride,
            ),
            vPlane = RawPlane(
                buffer = planes[2].buffer,
                rowStride = planes[2].rowStride,
                pixelStride = planes[2].pixelStride,
            ),
            cropRect = alignedCrop,
            previewCropRect = rawCrop,
        )
    }
}
