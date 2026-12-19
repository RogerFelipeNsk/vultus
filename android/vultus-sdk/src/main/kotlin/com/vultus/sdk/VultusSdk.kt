package com.vultus.sdk

import java.io.Closeable
import java.nio.ByteBuffer
import java.util.concurrent.atomic.AtomicLong

/**
 * Entrypoint for stateless T07 frame preprocessing and version inspection.
 */
object VultusSdk {
    /**
     * Returns the semantic version reported by `vultus-core`.
     */
    @JvmStatic
    fun coreVersion(): String = VultusNative.nativeVersion()

    /**
     * Validates and preprocesses the `[position, limit)` window of zero-copy direct [ByteBuffer] planes.
     *
     * Only bytes inside `[buffer.position(), buffer.limit())` are read for each plane, without
     * mutating the caller's cursor (`position` / `limit`) and without copying pixel bytes.
     *
     * **Safety contract:** each direct [ByteBuffer] must remain valid (not reclaimed, e.g., an open
     * `ImageProxy`) and must not be mutated concurrently for the duration of this synchronous call.
     *
     * @throws VultusException if frame dimensions, strides, format, or buffer types/bounds are invalid.
     */
    @JvmStatic
    @JvmOverloads
    @Throws(VultusException::class)
    fun preprocessFrame(
        descriptor: FrameDescriptor,
        yBuffer: ByteBuffer,
        uBuffer: ByteBuffer? = null,
        vBuffer: ByteBuffer? = null,
    ): FrameAnalysisResult = VultusNative.nativePreprocessDirect(
        width = descriptor.width,
        height = descriptor.height,
        pixelFormat = descriptor.pixelFormat.code,
        yuvRange = descriptor.yuvRange.code,
        rotationDegrees = descriptor.rotation.degrees,
        mirrored = descriptor.mirrored,
        timestampNs = descriptor.timestampNs,
        yBuffer = yBuffer,
        yOffset = yBuffer.position(),
        yLen = yBuffer.remaining(),
        yStride = descriptor.yStride,
        uBuffer = uBuffer,
        uOffset = uBuffer?.position() ?: 0,
        uLen = uBuffer?.remaining() ?: 0,
        uStride = descriptor.uStride,
        uPixelStride = descriptor.uPixelStride,
        vBuffer = vBuffer,
        vOffset = vBuffer?.position() ?: 0,
        vLen = vBuffer?.remaining() ?: 0,
        vStride = descriptor.vStride,
        vPixelStride = descriptor.vPixelStride,
    ).toPublic()

    /**
     * Validates and preprocesses a camera/synthetic frame from JVM [ByteArray] planes.
     *
     * @throws VultusException if frame dimensions, strides, or format are invalid.
     */
    @JvmStatic
    @JvmOverloads
    @Throws(VultusException::class)
    fun preprocessFrameBytes(
        descriptor: FrameDescriptor,
        yBytes: ByteArray,
        uBytes: ByteArray? = null,
        vBytes: ByteArray? = null,
    ): FrameAnalysisResult = VultusNative.nativePreprocessBytes(
        width = descriptor.width,
        height = descriptor.height,
        pixelFormat = descriptor.pixelFormat.code,
        yuvRange = descriptor.yuvRange.code,
        rotationDegrees = descriptor.rotation.degrees,
        mirrored = descriptor.mirrored,
        timestampNs = descriptor.timestampNs,
        yBytes = yBytes,
        yStride = descriptor.yStride,
        uBytes = uBytes,
        uStride = descriptor.uStride,
        uPixelStride = descriptor.uPixelStride,
        vBytes = vBytes,
        vStride = descriptor.vStride,
        vPixelStride = descriptor.vPixelStride,
    ).toPublic()
}

/**
 * Stateful `tract` inference engine backed by `vultus-core` and `vultus-infer` (`ADR-0011`).
 *
 * Call [close] when done to release native model plans deterministically.
 */
class VultusEngine private constructor(handle: Long) : Closeable {
    private val nativeHandle = AtomicLong(handle)

    /**
     * Forwards the `[position, limit)` window of zero-copy direct [ByteBuffer] planes through the
     * T07 `tract` pipeline (`detect -> align -> embed`).
     *
     * Only bytes inside `[buffer.position(), buffer.limit())` are read for each plane, without
     * mutating `position` or `limit` and without copying pixel bytes.
     *
     * **Safety contract:** each direct [ByteBuffer] must remain valid and unmutated concurrently
     * for the duration of this synchronous call.
     *
     * @throws VultusException on invalid frame layout, closed engine, non-direct/out-of-bounds buffer, or runtime error.
     */
    @JvmOverloads
    @Throws(VultusException::class)
    fun analyzeFrame(
        descriptor: FrameDescriptor,
        yBuffer: ByteBuffer,
        uBuffer: ByteBuffer? = null,
        vBuffer: ByteBuffer? = null,
    ): FrameAnalysisResult {
        val h = requireOpenHandle()
        return VultusNative.nativeAnalyzeDirect(
            handle = h,
            width = descriptor.width,
            height = descriptor.height,
            pixelFormat = descriptor.pixelFormat.code,
            yuvRange = descriptor.yuvRange.code,
            rotationDegrees = descriptor.rotation.degrees,
            mirrored = descriptor.mirrored,
            timestampNs = descriptor.timestampNs,
            yBuffer = yBuffer,
            yOffset = yBuffer.position(),
            yLen = yBuffer.remaining(),
            yStride = descriptor.yStride,
            uBuffer = uBuffer,
            uOffset = uBuffer?.position() ?: 0,
            uLen = uBuffer?.remaining() ?: 0,
            uStride = descriptor.uStride,
            uPixelStride = descriptor.uPixelStride,
            vBuffer = vBuffer,
            vOffset = vBuffer?.position() ?: 0,
            vLen = vBuffer?.remaining() ?: 0,
            vStride = descriptor.vStride,
            vPixelStride = descriptor.vPixelStride,
        ).toPublic()
    }

    /**
     * Forwards a [ByteArray]-backed frame through the T07 `tract` pipeline.
     *
     * @throws VultusException on invalid frame layout, closed engine, or runtime error.
     */
    @JvmOverloads
    @Throws(VultusException::class)
    fun analyzeFrameBytes(
        descriptor: FrameDescriptor,
        yBytes: ByteArray,
        uBytes: ByteArray? = null,
        vBytes: ByteArray? = null,
    ): FrameAnalysisResult {
        val h = requireOpenHandle()
        return VultusNative.nativeAnalyzeBytes(
            handle = h,
            width = descriptor.width,
            height = descriptor.height,
            pixelFormat = descriptor.pixelFormat.code,
            yuvRange = descriptor.yuvRange.code,
            rotationDegrees = descriptor.rotation.degrees,
            mirrored = descriptor.mirrored,
            timestampNs = descriptor.timestampNs,
            yBytes = yBytes,
            yStride = descriptor.yStride,
            uBytes = uBytes,
            uStride = descriptor.uStride,
            uPixelStride = descriptor.uPixelStride,
            vBytes = vBytes,
            vStride = descriptor.vStride,
            vPixelStride = descriptor.vPixelStride,
        ).toPublic()
    }

    override fun close() {
        val h = nativeHandle.getAndSet(0L)
        if (h != 0L) {
            VultusNative.nativeDestroyEngine(h)
        }
    }

    private fun requireOpenHandle(): Long {
        val h = nativeHandle.get()
        if (h == 0L) {
            throw VultusException(
                numericCode = 5001,
                codeStr = "VLT_INFERENCE_FAILED",
                message = "VultusEngine já foi fechado",
                actionableHint = null,
            )
        }
        return h
    }

    companion object {
        /**
         * Loads and SHA-256-verifies `BlazeFace` and `SFace` ONNX files from device storage (`REQ-MOD-007`).
         *
         * @throws VultusException on missing files, digest mismatch, or invalid ONNX graph.
         */
        @JvmStatic
        @Throws(VultusException::class)
        fun load(
            blazefacePath: String,
            blazefaceSha256Hex: String,
            sfacePath: String,
            sfaceSha256Hex: String,
        ): VultusEngine {
            val handle = VultusNative.nativeCreateEngine(
                bfPath = blazefacePath,
                bfSha256Hex = blazefaceSha256Hex,
                sfPath = sfacePath,
                sfSha256Hex = sfaceSha256Hex,
            )
            return VultusEngine(handle)
        }

        /**
         * Loads and SHA-256-verifies only the `BlazeFace` ONNX detector (`REQ-MOD-007`, `REQ-PLT-003`).
         *
         * Subsequent [analyzeFrame] / [analyzeFrameBytes] calls run preprocessing and face
         * detection without loading `SFace` or extracting embeddings (`embedding == null`).
         *
         * @throws VultusException on missing file, invalid SHA-256 hex, digest mismatch, or invalid ONNX graph.
         */
        @JvmStatic
        @Throws(VultusException::class)
        fun loadDetector(
            blazefacePath: String,
            blazefaceSha256Hex: String,
        ): VultusEngine {
            val handle = VultusNative.nativeCreateDetectorEngine(
                bfPath = blazefacePath,
                bfSha256Hex = blazefaceSha256Hex,
            )
            return VultusEngine(handle)
        }
    }
}
