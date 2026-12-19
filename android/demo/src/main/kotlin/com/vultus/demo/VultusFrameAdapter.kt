package com.vultus.demo

import com.vultus.sdk.FrameAnalysisResult
import com.vultus.sdk.FrameDescriptor
import com.vultus.sdk.PixelFormat
import com.vultus.sdk.Rotation
import com.vultus.sdk.VultusEngine
import com.vultus.sdk.VultusException
import com.vultus.sdk.VultusSdk
import com.vultus.sdk.YuvRange
import java.nio.ByteBuffer

/**
 * Pure-JVM representation of a single camera image plane (`Y`, `U`, or `V`).
 *
 * Keeps the caller's [ByteBuffer] cursor (`position` / `limit`) untouched.
 */
data class RawPlane(
    val buffer: ByteBuffer,
    val rowStride: Int,
    val pixelStride: Int,
)

/**
 * Axis-aligned crop rectangle in sensor pixel coordinates `[left, right) x [top, bottom)`.
 */
data class CropWindow(
    val left: Int,
    val top: Int,
    val right: Int,
    val bottom: Int,
) {
    val width: Int get() = right - left
    val height: Int get() = bottom - top
}

/**
 * Pure-JVM snapshot of a CameraX `YUV_420_888` frame extracted from `ImageProxy`.
 */
data class RawCameraFrame(
    val width: Int,
    val height: Int,
    val format: Int,
    val rotationDegrees: Int,
    val timestampNs: Long,
    val yPlane: RawPlane,
    val uPlane: RawPlane,
    val vPlane: RawPlane,
    val cropRect: CropWindow = CropWindow(0, 0, width, height),
    val previewCropRect: CropWindow = cropRect,
)

/**
 * Typed reasons for rejecting a frame before or during `VultusSdk.preprocessFrame`.
 */
enum class FrameRejectionReason {
    UNSUPPORTED_FORMAT,
    INVALID_PLANE_COUNT,
    INVALID_DIMENSIONS,
    INVALID_Y_PIXEL_STRIDE,
    NON_DIRECT_BUFFER,
    INVALID_ROTATION,
    INVALID_TIMESTAMP,
    INVALID_CROP_RECT,
    BUFFER_TOO_SHORT_FOR_CROP,
    SDK_ERROR,
}

/**
 * Typed, safe exception produced by [VultusFrameAdapter] (`REQ-CAP-009`).
 *
 * Never embeds pixel bytes, frame hashes, or device identifiers.
 */
class FrameAdapterException(
    val reason: FrameRejectionReason,
    val numericCode: Int,
    val codeStr: String,
    override val message: String,
    cause: Throwable? = null,
) : Exception(message, cause)

/**
 * Outcome returned after successful synchronous preprocessing or detection in Rust.
 */
data class PreprocessedFrameOutcome(
    val analysis: FrameAnalysisResult,
    val latencyNs: Long,
    val sensorWidth: Int = analysis.uprightWidth,
    val sensorHeight: Int = analysis.uprightHeight,
    val rotationDegrees: Int = 0,
    val analyzedCrop: CropWindow = CropWindow(0, 0, sensorWidth, sensorHeight),
    val previewCrop: CropWindow = analyzedCrop,
)

/**
 * Abstraction over [VultusSdk.preprocessFrame] enabling unit tests with an independent
 * reference implementation while keeping the production adapter path identical.
 */
fun interface FramePreprocessor {
    @Throws(VultusException::class)
    fun preprocessFrame(
        descriptor: FrameDescriptor,
        yBuffer: ByteBuffer,
        uBuffer: ByteBuffer?,
        vBuffer: ByteBuffer?,
    ): FrameAnalysisResult
}

/**
 * Production [FramePreprocessor] delegating synchronously to `VultusSdk.preprocessFrame`
 * from `vultus-sdk-release.aar`.
 */
object RealVultusPreprocessor : FramePreprocessor {
    @Throws(VultusException::class)
    override fun preprocessFrame(
        descriptor: FrameDescriptor,
        yBuffer: ByteBuffer,
        uBuffer: ByteBuffer?,
        vBuffer: ByteBuffer?,
    ): FrameAnalysisResult = VultusSdk.preprocessFrame(
        descriptor = descriptor,
        yBuffer = yBuffer,
        uBuffer = uBuffer,
        vBuffer = vBuffer,
    )
}

/**
 * Production detector-backed [FramePreprocessor] delegating synchronously to [VultusEngine.analyzeFrame]
 * (`AC1`, `AC2`, `AC4`) without SFace/embeddings.
 */
class EngineFrameAnalyzer(
    private val engine: VultusEngine,
) : FramePreprocessor {
    @Throws(VultusException::class)
    override fun preprocessFrame(
        descriptor: FrameDescriptor,
        yBuffer: ByteBuffer,
        uBuffer: ByteBuffer?,
        vBuffer: ByteBuffer?,
    ): FrameAnalysisResult = engine.analyzeFrame(
        descriptor = descriptor,
        yBuffer = yBuffer,
        uBuffer = uBuffer,
        vBuffer = vBuffer,
    )
}

/**
 * Validates CameraX `YUV_420_888` frames and forwards `[position, limit)` zero-copy planes
 * in `Y/U/V` order to [FramePreprocessor] (`REQ-CAP-002`).
 *
 * Contract details:
 * - **Color range:** uses [YuvRange.FULL] (Android Camera2/CameraX default; hypothesis to confirm
 *   empirically on physical hardware in T09b).
 * - **Timestamp:** forwards `imageInfo.timestamp` in monotonic nanoseconds.
 * - **Orientation:** applies `rotationDegrees` (`0/90/180/270`) and sets `mirrored = false`
 *   because CameraX `ImageAnalysis` delivers un-mirrored sensor pixels even for the front camera
 *   (`PreviewView` mirrors only the visual preview).
 * - **Zero-copy & cursor preservation:** original `ByteBuffer` `position()` and `limit()` are
 *   never mutated or rewound. Partial `cropRect` with even coordinates/dimensions uses zero-copy
 *   `.duplicate()` views relative to each plane's original `position()`.
 * - **Borrow safety:** buffers are borrowed strictly synchronously during [process] and must not
 *   be retained or mutated concurrently; callers must close `ImageProxy` in `finally`.
 */
class VultusFrameAdapter(
    private val preprocessor: FramePreprocessor = RealVultusPreprocessor,
    private val clockNs: () -> Long = System::nanoTime,
) {
    /**
     * Validates [frame] and synchronously invokes [preprocessor].
     *
     * @throws FrameAdapterException if format, dimensions, pixel strides, buffer type, cropRect,
     * rotation, timestamp, or the native SDK rejects the frame.
     */
    @Throws(FrameAdapterException::class)
    fun process(frame: RawCameraFrame): PreprocessedFrameOutcome {
        if (frame.format != YUV_420_888_FORMAT) {
            throw FrameAdapterException(
                reason = FrameRejectionReason.UNSUPPORTED_FORMAT,
                numericCode = INVALID_FRAME_CODE,
                codeStr = INVALID_FRAME_STR,
                message = "Formato de imagem não suportado: esperado YUV_420_888 (35), recebido ${frame.format}.",
            )
        }
        if (frame.width <= 0 || frame.height <= 0 || frame.width % 2 != 0 || frame.height % 2 != 0) {
            throw FrameAdapterException(
                reason = FrameRejectionReason.INVALID_DIMENSIONS,
                numericCode = INVALID_FRAME_CODE,
                codeStr = INVALID_FRAME_STR,
                message = "Dimensões inválidas para YUV_420_888: ${frame.width}x${frame.height}.",
            )
        }
        if (frame.timestampNs < 0L) {
            throw FrameAdapterException(
                reason = FrameRejectionReason.INVALID_TIMESTAMP,
                numericCode = INVALID_FRAME_CODE,
                codeStr = INVALID_FRAME_STR,
                message = "Timestamp negativo inválido.",
            )
        }

        val rotation = when (frame.rotationDegrees) {
            0 -> Rotation.DEG_0
            90 -> Rotation.DEG_90
            180 -> Rotation.DEG_180
            270 -> Rotation.DEG_270
            else -> throw FrameAdapterException(
                reason = FrameRejectionReason.INVALID_ROTATION,
                numericCode = INVALID_FRAME_CODE,
                codeStr = INVALID_FRAME_STR,
                message = "Rotação inválida: ${frame.rotationDegrees}° (esperado 0, 90, 180 ou 270).",
            )
        }

        if (frame.yPlane.pixelStride != 1) {
            throw FrameAdapterException(
                reason = FrameRejectionReason.INVALID_Y_PIXEL_STRIDE,
                numericCode = INVALID_FRAME_CODE,
                codeStr = INVALID_FRAME_STR,
                message = "pixelStride do plano Y deve ser 1, recebido ${frame.yPlane.pixelStride}.",
            )
        }

        if (!frame.yPlane.buffer.isDirect || !frame.uPlane.buffer.isDirect || !frame.vPlane.buffer.isDirect) {
            throw FrameAdapterException(
                reason = FrameRejectionReason.NON_DIRECT_BUFFER,
                numericCode = INVALID_FRAME_CODE,
                codeStr = INVALID_FRAME_STR,
                message = "Todos os planos Y/U/V devem usar ByteBuffer direto (allocateDirect).",
            )
        }

        val crop = frame.cropRect
        if (crop.left < 0 || crop.top < 0 || crop.right > frame.width || crop.bottom > frame.height ||
            crop.width <= 0 || crop.height <= 0
        ) {
            throw FrameAdapterException(
                reason = FrameRejectionReason.INVALID_CROP_RECT,
                numericCode = INVALID_FRAME_CODE,
                codeStr = INVALID_FRAME_STR,
                message = "cropRect fora dos limites do frame ${frame.width}x${frame.height}.",
            )
        }
        if (crop.left % 2 != 0 || crop.top % 2 != 0 || crop.width % 2 != 0 || crop.height % 2 != 0) {
            throw FrameAdapterException(
                reason = FrameRejectionReason.INVALID_CROP_RECT,
                numericCode = INVALID_FRAME_CODE,
                codeStr = INVALID_FRAME_STR,
                message = "cropRect parcial em YUV 4:2:0 exige coordenadas e dimensões pares.",
            )
        }

        val isFullFrame = crop.left == 0 && crop.top == 0 &&
            crop.right == frame.width && crop.bottom == frame.height

        val targetWidth: Int
        val targetHeight: Int
        val yBuf: ByteBuffer
        val uBuf: ByteBuffer
        val vBuf: ByteBuffer

        if (isFullFrame) {
            targetWidth = frame.width
            targetHeight = frame.height
            yBuf = frame.yPlane.buffer
            uBuf = frame.uPlane.buffer
            vBuf = frame.vPlane.buffer
        } else {
            targetWidth = crop.width
            targetHeight = crop.height
            val cw = targetWidth / 2
            val ch = targetHeight / 2
            yBuf = sliceCropWindow(
                plane = frame.yPlane,
                rowOffset = crop.top,
                colOffset = crop.left,
                rows = targetHeight,
                samplesPerRow = targetWidth,
                planeName = "Y",
            )
            uBuf = sliceCropWindow(
                plane = frame.uPlane,
                rowOffset = crop.top / 2,
                colOffset = crop.left / 2,
                rows = ch,
                samplesPerRow = cw,
                planeName = "U",
            )
            vBuf = sliceCropWindow(
                plane = frame.vPlane,
                rowOffset = crop.top / 2,
                colOffset = crop.left / 2,
                rows = ch,
                samplesPerRow = cw,
                planeName = "V",
            )
        }

        val descriptor = FrameDescriptor(
            width = targetWidth,
            height = targetHeight,
            pixelFormat = PixelFormat.YUV_420_888,
            yuvRange = YuvRange.FULL,
            rotation = rotation,
            mirrored = false,
            timestampNs = frame.timestampNs,
            yStride = frame.yPlane.rowStride,
            uStride = frame.uPlane.rowStride,
            uPixelStride = frame.uPlane.pixelStride,
            vStride = frame.vPlane.rowStride,
            vPixelStride = frame.vPlane.pixelStride,
        )

        val startNs = clockNs()
        val result = try {
            preprocessor.preprocessFrame(descriptor, yBuf, uBuf, vBuf)
        } catch (e: VultusException) {
            throw FrameAdapterException(
                reason = FrameRejectionReason.SDK_ERROR,
                numericCode = e.numericCode,
                codeStr = e.codeStr,
                message = e.actionableHint?.takeIf { it.isNotBlank() } ?: e.message,
                cause = e,
            )
        } catch (e: UnsatisfiedLinkError) {
            throw FrameAdapterException(
                reason = FrameRejectionReason.SDK_ERROR,
                numericCode = INFERENCE_FAILED_CODE,
                codeStr = "VLT_NATIVE_LOAD_FAILED",
                message = "Falha ao carregar biblioteca nativa do SDK.",
                cause = e,
            )
        } catch (e: RuntimeException) {
            throw FrameAdapterException(
                reason = FrameRejectionReason.SDK_ERROR,
                numericCode = INFERENCE_FAILED_CODE,
                codeStr = "VLT_RUNTIME_ERROR",
                message = "Falha inesperada no pré-processamento local.",
                cause = e,
            )
        }
        val elapsedNs = (clockNs() - startNs).coerceAtLeast(0L)
        return PreprocessedFrameOutcome(
            analysis = result,
            latencyNs = elapsedNs,
            sensorWidth = frame.width,
            sensorHeight = frame.height,
            rotationDegrees = frame.rotationDegrees,
            analyzedCrop = crop,
            previewCrop = frame.previewCropRect,
        )
    }

    private fun sliceCropWindow(
        plane: RawPlane,
        rowOffset: Int,
        colOffset: Int,
        rows: Int,
        samplesPerRow: Int,
        planeName: String,
    ): ByteBuffer {
        if (plane.pixelStride != 1 && plane.pixelStride != 2) {
            throw FrameAdapterException(
                reason = FrameRejectionReason.SDK_ERROR,
                numericCode = INVALID_FRAME_CODE,
                codeStr = INVALID_FRAME_STR,
                message = "pixelStride inválido no plano $planeName: ${plane.pixelStride}.",
            )
        }
        val rowSpan = (samplesPerRow - 1).toLong() * plane.pixelStride.toLong() + 1L
        if (plane.rowStride.toLong() < rowSpan) {
            throw FrameAdapterException(
                reason = FrameRejectionReason.BUFFER_TOO_SHORT_FOR_CROP,
                numericCode = INVALID_FRAME_CODE,
                codeStr = INVALID_FRAME_STR,
                message = "rowStride insuficiente no plano $planeName para o cropRect.",
            )
        }

        val origPos = plane.buffer.position()
        val origLimit = plane.buffer.limit()
        val startOffset = origPos.toLong() +
            rowOffset.toLong() * plane.rowStride.toLong() +
            colOffset.toLong() * plane.pixelStride.toLong()
        val minSpan = (rows - 1).toLong() * plane.rowStride.toLong() + rowSpan
        val endOffset = startOffset + minSpan

        if (startOffset < origPos.toLong() || endOffset > origLimit.toLong()) {
            throw FrameAdapterException(
                reason = FrameRejectionReason.BUFFER_TOO_SHORT_FOR_CROP,
                numericCode = INVALID_FRAME_CODE,
                codeStr = INVALID_FRAME_STR,
                message = "Buffer insuficiente no plano $planeName para o cropRect informado.",
            )
        }

        val dup = plane.buffer.duplicate()
        dup.limit(endOffset.toInt())
        dup.position(startOffset.toInt())
        return dup
    }

    companion object {
        /** Android `ImageFormat.YUV_420_888` numeric constant (`0x23`). */
        const val YUV_420_888_FORMAT: Int = 35
        private const val INVALID_FRAME_CODE: Int = 1001
        private const val INFERENCE_FAILED_CODE: Int = 5001
        private const val INVALID_FRAME_STR: String = "VLT_INVALID_FRAME"
    }
}
