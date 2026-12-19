package com.vultus.sdk

import java.nio.ByteBuffer

/**
 * Pixel layouts supported by the shared Rust `vultus-core` pipeline (`REQ-CAP-002`).
 */
enum class PixelFormat(internal val code: Int) {
    /** Semi-planar YUV 4:2:0 with interleaved `VU` chroma plane. */
    NV21(0),
    /** Semi-planar YUV 4:2:0 with interleaved `UV` chroma plane. */
    NV12(1),
    /** Planar YUV 4:2:0 (`Y`, `U`, `V` contiguous). */
    I420(2),
    /** Android `ImageFormat.YUV_420_888` 3-plane YUV 4:2:0 with arbitrary strides. */
    YUV_420_888(3),
    /** Packed 24-bit RGB (`R`, `G`, `B`). */
    RGB8(4),
    /** Packed 32-bit BGRA (`B`, `G`, `R`, `A`). */
    BGRA8(5),
}

/**
 * YUV color value range used during BT.601 conversion (`REQ-CAP-002`).
 */
enum class YuvRange(internal val code: Int) {
    /** Full `[0, 255]` JFIF range (Android Camera2/CameraX default). */
    FULL(0),
    /** Studio/video BT.601 limited range. */
    LIMITED(1),
}

/**
 * Clockwise sensor rotation degrees applied to normalize frames upright (`REQ-CAP-002`).
 */
enum class Rotation(internal val degrees: Int) {
    DEG_0(0),
    DEG_90(90),
    DEG_180(180),
    DEG_270(270),
}

/**
 * Metadata and stride layout describing a borrowed camera/synthetic frame (`REQ-CAP-002`).
 */
data class FrameDescriptor @JvmOverloads constructor(
    val width: Int,
    val height: Int,
    val pixelFormat: PixelFormat,
    val yuvRange: YuvRange = YuvRange.FULL,
    val rotation: Rotation = Rotation.DEG_0,
    val mirrored: Boolean = false,
    val timestampNs: Long = 0L,
    val yStride: Int,
    val uStride: Int = 0,
    val uPixelStride: Int = 0,
    val vStride: Int = 0,
    val vPixelStride: Int = 0,
)

/**
 * Verifiable outcome produced by forwarding a frame through the T07 Rust pipeline.
 */
data class FrameAnalysisResult(
    val uprightWidth: Int,
    val uprightHeight: Int,
    val tensorLen: Int,
    val tensorDigestFnv1a: Long,
    val facesDetected: Int,
    val topBoxX: Float,
    val topBoxY: Float,
    val topBoxW: Float,
    val topBoxH: Float,
    val topConfidence: Float,
    val embedding: FloatArray?,
    val embeddingDigestFnv1a: Long,
) {
    override fun equals(other: Any?): Boolean {
        if (this === other) return true
        if (other !is FrameAnalysisResult) return false
        return uprightWidth == other.uprightWidth &&
            uprightHeight == other.uprightHeight &&
            tensorLen == other.tensorLen &&
            tensorDigestFnv1a == other.tensorDigestFnv1a &&
            facesDetected == other.facesDetected &&
            topBoxX == other.topBoxX &&
            topBoxY == other.topBoxY &&
            topBoxW == other.topBoxW &&
            topBoxH == other.topBoxH &&
            topConfidence == other.topConfidence &&
            embedding.contentEquals(other.embedding) &&
            embeddingDigestFnv1a == other.embeddingDigestFnv1a
    }

    override fun hashCode(): Int {
        var result = uprightWidth
        result = 31 * result + uprightHeight
        result = 31 * result + tensorLen
        result = 31 * result + tensorDigestFnv1a.hashCode()
        result = 31 * result + facesDetected
        result = 31 * result + topBoxX.hashCode()
        result = 31 * result + topBoxY.hashCode()
        result = 31 * result + topBoxW.hashCode()
        result = 31 * result + topBoxH.hashCode()
        result = 31 * result + topConfidence.hashCode()
        result = 31 * result + (embedding?.contentHashCode() ?: 0)
        result = 31 * result + embeddingDigestFnv1a.hashCode()
        return result
    }
}

/**
 * Typed error raised across the JNI boundary without panicking (`REQ-CAP-009`).
 */
class VultusException(
    val numericCode: Int,
    val codeStr: String,
    override val message: String,
    val actionableHint: String?,
) : Exception(message)

/**
 * Raw JNI projection constructed directly by `crates/vultus-ffi`.
 */
internal class NativeFrameOutcome(
    val uprightWidth: Int,
    val uprightHeight: Int,
    val tensorLen: Int,
    val tensorDigest: Long,
    val facesDetected: Int,
    val topBoxX: Float,
    val topBoxY: Float,
    val topBoxW: Float,
    val topBoxH: Float,
    val topConfidence: Float,
    val embedding: FloatArray?,
    val embeddingDigest: Long,
) {
    fun toPublic(): FrameAnalysisResult = FrameAnalysisResult(
        uprightWidth = uprightWidth,
        uprightHeight = uprightHeight,
        tensorLen = tensorLen,
        tensorDigestFnv1a = tensorDigest,
        facesDetected = facesDetected,
        topBoxX = topBoxX,
        topBoxY = topBoxY,
        topBoxW = topBoxW,
        topBoxH = topBoxH,
        topConfidence = topConfidence,
        embedding = embedding,
        embeddingDigestFnv1a = embeddingDigest,
    )
}

internal object VultusNative {
    init {
        System.loadLibrary("vultus_ffi")
    }

    /** Registers a `VaultFacade` with Rust and returns an opaque handle (`0` on failure). */
    external fun nativeVaultRegister(facade: Any): Long

    /** Releases a vault handle (idempotent). */
    external fun nativeVaultRelease(handle: Long)

    @Throws(VultusException::class)
    external fun nativeAutoCaptureCreate(
        maxAttempts: Int,
        sessionTimeoutMs: Long,
        minQualityScore: Float,
        startedAtNs: Long,
    ): Long

    @Throws(VultusException::class)
    external fun nativeAutoCaptureObserve(
        handle: Long,
        kind: Int,
        score: Float,
        issues: IntArray?,
        nowNs: Long,
    ): LongArray

    @Throws(VultusException::class)
    external fun nativeAutoCaptureAdvanceTime(handle: Long, nowNs: Long): LongArray

    @Throws(VultusException::class)
    external fun nativeAutoCaptureCompleteProcessing(handle: Long, token: Long, nowNs: Long): LongArray

    @Throws(VultusException::class)
    external fun nativeAutoCaptureRecordProcessingFailure(
        handle: Long,
        token: Long,
        issues: IntArray?,
        nowNs: Long,
    ): LongArray

    @Throws(VultusException::class)
    external fun nativeAutoCaptureState(handle: Long): LongArray

    external fun nativeAutoCaptureClose(handle: Long)

    external fun nativeAutoCaptureLiveCounts(): LongArray

    external fun nativeVersion(): String

    @Throws(VultusException::class)
    external fun nativeCreateEngine(
        bfPath: String,
        bfSha256Hex: String,
        sfPath: String,
        sfSha256Hex: String,
    ): Long

    @Throws(VultusException::class)
    external fun nativeCreateDetectorEngine(
        bfPath: String,
        bfSha256Hex: String,
    ): Long

    external fun nativeDestroyEngine(handle: Long)

    @Throws(VultusException::class)
    external fun nativePreprocessDirect(
        width: Int,
        height: Int,
        pixelFormat: Int,
        yuvRange: Int,
        rotationDegrees: Int,
        mirrored: Boolean,
        timestampNs: Long,
        yBuffer: ByteBuffer,
        yOffset: Int,
        yLen: Int,
        yStride: Int,
        uBuffer: ByteBuffer?,
        uOffset: Int,
        uLen: Int,
        uStride: Int,
        uPixelStride: Int,
        vBuffer: ByteBuffer?,
        vOffset: Int,
        vLen: Int,
        vStride: Int,
        vPixelStride: Int,
    ): NativeFrameOutcome

    @Throws(VultusException::class)
    external fun nativePreprocessBytes(
        width: Int,
        height: Int,
        pixelFormat: Int,
        yuvRange: Int,
        rotationDegrees: Int,
        mirrored: Boolean,
        timestampNs: Long,
        yBytes: ByteArray,
        yStride: Int,
        uBytes: ByteArray?,
        uStride: Int,
        uPixelStride: Int,
        vBytes: ByteArray?,
        vStride: Int,
        vPixelStride: Int,
    ): NativeFrameOutcome

    @Throws(VultusException::class)
    external fun nativeAnalyzeDirect(
        handle: Long,
        width: Int,
        height: Int,
        pixelFormat: Int,
        yuvRange: Int,
        rotationDegrees: Int,
        mirrored: Boolean,
        timestampNs: Long,
        yBuffer: ByteBuffer,
        yOffset: Int,
        yLen: Int,
        yStride: Int,
        uBuffer: ByteBuffer?,
        uOffset: Int,
        uLen: Int,
        uStride: Int,
        uPixelStride: Int,
        vBuffer: ByteBuffer?,
        vOffset: Int,
        vLen: Int,
        vStride: Int,
        vPixelStride: Int,
    ): NativeFrameOutcome

    @Throws(VultusException::class)
    external fun nativeAnalyzeBytes(
        handle: Long,
        width: Int,
        height: Int,
        pixelFormat: Int,
        yuvRange: Int,
        rotationDegrees: Int,
        mirrored: Boolean,
        timestampNs: Long,
        yBytes: ByteArray,
        yStride: Int,
        uBytes: ByteArray?,
        uStride: Int,
        uPixelStride: Int,
        vBytes: ByteArray?,
        vStride: Int,
        vPixelStride: Int,
    ): NativeFrameOutcome
}
