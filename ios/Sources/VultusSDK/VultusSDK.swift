import Foundation
import VultusFFI

public enum VultusPixelFormat: UInt32 {
    case nv21 = 0
    case nv12 = 1
    case i420 = 2
    case yuv420_888 = 3
    case rgb8 = 4
    case bgra8 = 5
}

public enum VultusYuvRange: UInt32 {
    case full = 0
    case limited = 1
}

public enum VultusRotation: UInt16 {
    case deg0 = 0
    case deg90 = 90
    case deg180 = 180
    case deg270 = 270
}

public struct VultusFfiNativeError: Error, Equatable, CustomStringConvertible {
    public let numericCode: UInt32
    public let code: String
    public let message: String
    public let actionableHint: String?

    public init(numericCode: UInt32, code: String, message: String, actionableHint: String? = nil) {
        self.numericCode = numericCode
        self.code = code
        self.message = message
        self.actionableHint = actionableHint
    }

    public var description: String {
        if let actionableHint {
            return "\(code) (\(numericCode)): \(message) [hint: \(actionableHint)]"
        }
        return "\(code) (\(numericCode)): \(message)"
    }
}

public struct VultusFrameAnalysisResult: Equatable {
    public let uprightWidth: UInt32
    public let uprightHeight: UInt32
    public let tensorLen: UInt32
    public let tensorDigestFnv1a: UInt64
    public let facesDetected: UInt32
    public let topBboxX: Float
    public let topBboxY: Float
    public let topBboxWidth: Float
    public let topBboxHeight: Float
    public let topConfidence: Float
    public let embeddingLen: UInt32
    public let embeddingDigestFnv1a: UInt64

    init(cResult: VultusFrameResult) {
        self.uprightWidth = cResult.upright_width
        self.uprightHeight = cResult.upright_height
        self.tensorLen = cResult.tensor_len
        self.tensorDigestFnv1a = cResult.tensor_digest_fnv1a
        self.facesDetected = cResult.faces_detected
        self.topBboxX = cResult.top_bbox_x
        self.topBboxY = cResult.top_bbox_y
        self.topBboxWidth = cResult.top_bbox_w
        self.topBboxHeight = cResult.top_bbox_h
        self.topConfidence = cResult.top_confidence
        self.embeddingLen = cResult.embedding_len
        self.embeddingDigestFnv1a = cResult.embedding_digest_fnv1a
    }
}

public struct VultusFrameDescriptor {
    public let width: UInt32
    public let height: UInt32
    public let pixelFormat: VultusPixelFormat
    public let yuvRange: VultusYuvRange
    public let rotationDegrees: UInt16
    public let mirrored: Bool
    public let timestampNs: UInt64
    public let yPlane: Data
    public let yStride: Int
    public let uPlane: Data
    public let uStride: Int
    public let uPixelStride: Int
    public let vPlane: Data
    public let vStride: Int
    public let vPixelStride: Int

    public init(
        width: UInt32,
        height: UInt32,
        pixelFormat: VultusPixelFormat,
        yuvRange: VultusYuvRange = .full,
        rotation: VultusRotation = .deg0,
        mirrored: Bool = false,
        timestampNs: UInt64 = 0,
        yPlane: Data,
        yStride: Int,
        uPlane: Data = Data(),
        uStride: Int = 0,
        uPixelStride: Int = 0,
        vPlane: Data = Data(),
        vStride: Int = 0,
        vPixelStride: Int = 0
    ) {
        self.init(
            width: width,
            height: height,
            pixelFormat: pixelFormat,
            yuvRange: yuvRange,
            rawRotationDegrees: rotation.rawValue,
            mirrored: mirrored,
            timestampNs: timestampNs,
            yPlane: yPlane,
            yStride: yStride,
            uPlane: uPlane,
            uStride: uStride,
            uPixelStride: uPixelStride,
            vPlane: vPlane,
            vStride: vStride,
            vPixelStride: vPixelStride
        )
    }

    public init(
        width: UInt32,
        height: UInt32,
        pixelFormat: VultusPixelFormat,
        yuvRange: VultusYuvRange = .full,
        rawRotationDegrees: UInt16,
        mirrored: Bool = false,
        timestampNs: UInt64 = 0,
        yPlane: Data,
        yStride: Int,
        uPlane: Data = Data(),
        uStride: Int = 0,
        uPixelStride: Int = 0,
        vPlane: Data = Data(),
        vStride: Int = 0,
        vPixelStride: Int = 0
    ) {
        self.width = width
        self.height = height
        self.pixelFormat = pixelFormat
        self.yuvRange = yuvRange
        self.rotationDegrees = rawRotationDegrees
        self.mirrored = mirrored
        self.timestampNs = timestampNs
        self.yPlane = yPlane
        self.yStride = yStride
        self.uPlane = uPlane
        self.uStride = uStride
        self.uPixelStride = uPixelStride
        self.vPlane = vPlane
        self.vStride = vStride
        self.vPixelStride = vPixelStride
    }
}

public enum VultusSDK {
    public static func version() -> String {
        guard let ptr = vultus_ffi_version() else {
            return ""
        }
        return String(cString: ptr)
    }

    public static func preprocessFrame(_ frame: VultusFrameDescriptor) throws -> VultusFrameAnalysisResult {
        var cResult = VultusFrameResult()
        var cError = VultusFfiError()

        let rc: Int32 = withBorrowedPlanes(frame) { cInput in
            var mutableInput = cInput
            return vultus_preprocess_frame(&mutableInput, &cResult, &cError)
        }

        if rc != 0 {
            throw consumeFfiError(&cError)
        }
        return VultusFrameAnalysisResult(cResult: cResult)
    }
}

/// Thread-safe Swift owner of the native `VultusEngineHandle` (`BlazeFace` single-model mode).
///
/// Concurrent `analyzeFrame` and `close` calls are serialized via `NSLock`; after `close()`,
/// subsequent `analyzeFrame` calls fail cleanly with `VLT_INFERENCE_FAILED` without touching
/// the freed native pointer, and `deinit` guarantees destruction if `close()` was not called.
public final class VultusEngine: @unchecked Sendable {
    private let lock = NSLock()
    private var handle: OpaquePointer?
    private var closed = false

    public init(blazefaceModelPath: String, blazefaceSha256Hex: String) throws {
        var ptr: OpaquePointer?
        var cError = VultusFfiError()

        let rc: Int32 = blazefaceModelPath.withCString { bfPathPtr in
            blazefaceSha256Hex.withCString { bfShaPtr in
                vultus_engine_create_detector(bfPathPtr, bfShaPtr, &ptr, &cError)
            }
        }

        if rc != 0 || ptr == nil {
            if let leaked = ptr {
                vultus_engine_destroy(leaked)
            }
            throw consumeFfiError(&cError)
        }

        self.handle = ptr
    }

    deinit {
        close()
    }

    public var isClosed: Bool {
        lock.lock()
        defer { lock.unlock() }
        return closed || handle == nil
    }

    public func close() {
        lock.lock()
        defer { lock.unlock() }
        if let ptr = handle {
            handle = nil
            closed = true
            vultus_engine_destroy(ptr)
        } else {
            closed = true
        }
    }

    public func analyzeFrame(_ frame: VultusFrameDescriptor) throws -> VultusFrameAnalysisResult {
        lock.lock()
        defer { lock.unlock() }

        guard !closed, let ptr = handle else {
            throw VultusFfiNativeError(
                numericCode: 5001,
                code: "VLT_INFERENCE_FAILED",
                message: "VultusEngine já foi encerrado",
                actionableHint: nil
            )
        }

        var cResult = VultusFrameResult()
        var cError = VultusFfiError()

        let rc: Int32 = withBorrowedPlanes(frame) { cInput in
            var mutableInput = cInput
            return vultus_analyze_frame(ptr, &mutableInput, &cResult, &cError)
        }

        if rc != 0 {
            throw consumeFfiError(&cError)
        }
        return VultusFrameAnalysisResult(cResult: cResult)
    }
}

private func withBorrowedPlanes<R>(
    _ frame: VultusFrameDescriptor,
    body: (VultusFrameInput) -> R
) -> R {
    frame.yPlane.withUnsafeBytes { yBuf in
        frame.uPlane.withUnsafeBytes { uBuf in
            frame.vPlane.withUnsafeBytes { vBuf in
                let yPtr = yBuf.baseAddress?.assumingMemoryBound(to: UInt8.self)
                let uPtr = uBuf.baseAddress?.assumingMemoryBound(to: UInt8.self)
                let vPtr = vBuf.baseAddress?.assumingMemoryBound(to: UInt8.self)

                let cInput = VultusFrameInput(
                    width: frame.width,
                    height: frame.height,
                    pixel_format: frame.pixelFormat.rawValue,
                    yuv_range: frame.yuvRange.rawValue,
                    rotation_degrees: frame.rotationDegrees,
                    mirrored: frame.mirrored,
                    timestamp_ns: frame.timestampNs,
                    y_ptr: yPtr,
                    y_len: yBuf.count,
                    y_stride: max(0, frame.yStride),
                    u_ptr: uPtr,
                    u_len: uBuf.count,
                    u_stride: max(0, frame.uStride),
                    u_pixel_stride: max(0, frame.uPixelStride),
                    v_ptr: vPtr,
                    v_len: vBuf.count,
                    v_stride: max(0, frame.vStride),
                    v_pixel_stride: max(0, frame.vPixelStride)
                )
                return body(cInput)
            }
        }
    }
}

private func consumeFfiError(_ cError: inout VultusFfiError) -> VultusFfiNativeError {
    let code = cError.code_str.map { String(cString: $0) } ?? "VLT_INFERENCE_FAILED"
    let message = cError.message.map { String(cString: $0) } ?? "erro FFI desconhecido"
    let hint = cError.actionable_hint.map { String(cString: $0) }
    let numeric = cError.numeric_code
    vultus_error_free(&cError)
    return VultusFfiNativeError(
        numericCode: numeric,
        code: code,
        message: message,
        actionableHint: hint
    )
}
