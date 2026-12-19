package com.vultus.sample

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
 * Minimal compile-time consumer proving the packaged release AAR API surface is consumable.
 */
object ConsumerSmoke {
    fun coreVersion(): String = VultusSdk.coreVersion()

    fun runSyntheticPreprocess(width: Int, height: Int): FrameAnalysisResult {
        val y = ByteBuffer.allocateDirect(width * height)
        val uv = ByteBuffer.allocateDirect(width * (height / 2))
        val descriptor = FrameDescriptor(
            width = width,
            height = height,
            pixelFormat = PixelFormat.NV21,
            yuvRange = YuvRange.FULL,
            rotation = Rotation.DEG_90,
            mirrored = true,
            timestampNs = 1L,
            yStride = width,
            uStride = width,
            uPixelStride = 2,
        )
        return VultusSdk.preprocessFrame(descriptor, y, uv)
    }

    fun runWithModels(
        bfPath: String,
        bfSha256: String,
        sfPath: String,
        sfSha256: String,
        width: Int,
        height: Int,
    ): Result<FrameAnalysisResult> = try {
        val y = ByteBuffer.allocateDirect(width * height)
        val uv = ByteBuffer.allocateDirect(width * (height / 2))
        val descriptor = FrameDescriptor(
            width = width,
            height = height,
            pixelFormat = PixelFormat.NV21,
            yuvRange = YuvRange.FULL,
            rotation = Rotation.DEG_90,
            mirrored = true,
            timestampNs = 1L,
            yStride = width,
            uStride = width,
            uPixelStride = 2,
        )
        VultusEngine.load(bfPath, bfSha256, sfPath, sfSha256).use { engine ->
            Result.success(engine.analyzeFrame(descriptor, y, uv))
        }
    } catch (e: VultusException) {
        Result.failure(e)
    }
}
