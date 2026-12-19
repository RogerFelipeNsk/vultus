import CoreGraphics
import Foundation
import ImageIO
import VultusFFI
import VultusSDK
import XCTest

private struct RustReferenceReport: Decodable {
    let blazeface_sha256: String
    let fixture_sha256: String
    let id01_raw: ReferenceOutcome
    let synthetic_nv12: ReferenceOutcome
    let orientation_upright_digest: UInt64
    let orientation_upright_width: UInt32
    let orientation_upright_height: UInt32
}

private struct ReferenceOutcome: Decodable {
    let upright_width: UInt32
    let upright_height: UInt32
    let tensor_len: UInt32
    let tensor_digest_fnv1a: UInt64
    let faces_detected: UInt32
    let top_bbox_x: Float
    let top_bbox_y: Float
    let top_bbox_w: Float
    let top_bbox_h: Float
    let top_confidence: Float
    let embedding_len: UInt32
    let embedding_digest_fnv1a: UInt64
}

final class VultusSDKTests: XCTestCase {
    private static let blazefaceSha256 = "2d83bf713a7bf67b1d8d65b3d4eb297a4f1029bce51cf0d9f7723046648f10a7"

    private func testDir() throws -> URL {
        guard let dir = ProcessInfo.processInfo.environment["VULTUS_TEST_DIR"], !dir.isEmpty else {
            XCTFail("VULTUS_TEST_DIR não definido; provisione modelo e fixture externamente via cargo xtask ios")
            throw NSError(domain: "VultusSDKTests", code: 1)
        }
        return URL(fileURLWithPath: dir, isDirectory: true)
    }

    private func loadReference(_ dir: URL) throws -> RustReferenceReport {
        let refUrl = dir.appendingPathComponent("rust_reference.json")
        let data = try Data(contentsOf: refUrl)
        return try JSONDecoder().decode(RustReferenceReport.self, from: data)
    }

    private func makeEngine(_ dir: URL) throws -> VultusEngine {
        let modelUrl = dir.appendingPathComponent("blaze_face_short_range.onnx")
        XCTAssertTrue(FileManager.default.fileExists(atPath: modelUrl.path), "Modelo BlazeFace ausente em \(modelUrl.path)")
        return try VultusEngine(
            blazefaceModelPath: modelUrl.path,
            blazefaceSha256Hex: Self.blazefaceSha256
        )
    }

    private func makeAsymmetricRgb(width: Int, height: Int) -> [UInt8] {
        var rgb = [UInt8](repeating: 16, count: width * height * 3)
        for y in 0..<height {
            for x in 0..<width {
                let idx = (y * width + x) * 3
                rgb[idx] = UInt8((x * 17 + y * 5) % 200)
                rgb[idx + 1] = UInt8((x * 3 + y * 29) % 200)
                rgb[idx + 2] = 40
            }
        }
        for y in 1..<3 {
            for x in 2..<4 {
                let idx = (y * width + x) * 3
                rgb[idx] = 250
                rgb[idx + 1] = 20
                rgb[idx + 2] = 20
            }
        }
        return rgb
    }

    private func transformUprightToSensorRgb(
        upright: [UInt8],
        uprightW: Int,
        uprightH: Int,
        rotationDeg: UInt16,
        mirrored: Bool
    ) -> (bytes: [UInt8], width: Int, height: Int) {
        let (sw, sh): (Int, Int) = (rotationDeg == 90 || rotationDeg == 270) ? (uprightH, uprightW) : (uprightW, uprightH)
        var sensor = [UInt8](repeating: 0, count: sw * sh * 3)
        for uy in 0..<uprightH {
            for ux in 0..<uprightW {
                let mx = mirrored ? (uprightW - 1 - ux) : ux
                let (sx, sy): (Int, Int)
                switch rotationDeg {
                case 90:
                    sx = uy
                    sy = sh - 1 - mx
                case 180:
                    sx = sw - 1 - mx
                    sy = sh - 1 - uy
                case 270:
                    sx = sw - 1 - uy
                    sy = mx
                default:
                    sx = mx
                    sy = uy
                }
                let src = (uy * uprightW + ux) * 3
                let dst = (sy * sw + sx) * 3
                sensor[dst] = upright[src]
                sensor[dst + 1] = upright[src + 1]
                sensor[dst + 2] = upright[src + 2]
            }
        }
        return (sensor, sw, sh)
    }

    private func decodeJpegToBgra8(_ url: URL) throws -> (data: Data, width: Int, height: Int, stride: Int) {
        guard let source = CGImageSourceCreateWithURL(url as CFURL, nil),
              let cgImage = CGImageSourceCreateImageAtIndex(source, 0, nil)
        else {
            XCTFail("Falha ao decodificar JPEG via ImageIO: \(url.path)")
            throw NSError(domain: "VultusSDKTests", code: 2)
        }
        let w = cgImage.width
        let h = cgImage.height
        let stride = w * 4
        var bgra = Data(count: stride * h)
        let colorSpace = CGColorSpaceCreateDeviceRGB()
        let bitmapInfo = CGBitmapInfo.byteOrder32Little.rawValue | CGImageAlphaInfo.premultipliedFirst.rawValue
        let drawn = bgra.withUnsafeMutableBytes { raw -> Bool in
            guard let base = raw.baseAddress,
                  let ctx = CGContext(
                      data: base,
                      width: w,
                      height: h,
                      bitsPerComponent: 8,
                      bytesPerRow: stride,
                      space: colorSpace,
                      bitmapInfo: bitmapInfo
                  )
            else {
                return false
            }
            ctx.draw(cgImage, in: CGRect(x: 0, y: 0, width: w, height: h))
            return true
        }
        XCTAssertTrue(drawn, "Falha ao rasterizar CGImage para BGRA8")
        return (bgra, w, h, stride)
    }

    func testVersionAndLegacyDualConstructorRejectedOnIos() {
        XCTAssertEqual(VultusSDK.version(), "0.0.0")

        var err = VultusFfiError()
        var handle: OpaquePointer? = nil
        let rc = "/nonexistent/bf.onnx".withCString { bfp in
            Self.blazefaceSha256.withCString { bfs in
                "/nonexistent/sf.onnx".withCString { sfp in
                    Self.blazefaceSha256.withCString { sfs in
                        vultus_engine_create(bfp, bfs, sfp, sfs, &handle, &err)
                    }
                }
            }
        }
        XCTAssertEqual(rc, -1)
        XCTAssertNil(handle)
        XCTAssertEqual(err.numeric_code, 5001)
        let codeStr = err.code_str.map { String(cString: $0) }
        XCTAssertEqual(codeStr, "VLT_INFERENCE_FAILED")
        vultus_error_free(&err)
        XCTAssertNil(err.code_str)
    }

    func testBlazeFaceMatchesRustReferenceOnApprovedFaceFixture() throws {
        let dir = try testDir()
        let ref = try loadReference(dir)
        XCTAssertEqual(ref.blazeface_sha256, Self.blazefaceSha256)

        let engine = try makeEngine(dir)
        defer { engine.close() }

        let rawRgbUrl = dir.appendingPathComponent("id01_a_400x614_rgb8.bin")
        let rawRgbData = try Data(contentsOf: rawRgbUrl)
        XCTAssertEqual(rawRgbData.count, 400 * 614 * 3)

        let rawFrame = VultusFrameDescriptor(
            width: 400,
            height: 614,
            pixelFormat: .rgb8,
            yPlane: rawRgbData,
            yStride: 400 * 3
        )
        let swiftOut = try engine.analyzeFrame(rawFrame)

        XCTAssertEqual(swiftOut.uprightWidth, ref.id01_raw.upright_width)
        XCTAssertEqual(swiftOut.uprightHeight, ref.id01_raw.upright_height)
        XCTAssertEqual(swiftOut.tensorLen, ref.id01_raw.tensor_len)
        XCTAssertEqual(swiftOut.tensorDigestFnv1a, ref.id01_raw.tensor_digest_fnv1a)
        XCTAssertEqual(swiftOut.facesDetected, 1)
        XCTAssertEqual(swiftOut.facesDetected, ref.id01_raw.faces_detected)
        XCTAssertEqual(swiftOut.embeddingLen, 0)
        XCTAssertEqual(swiftOut.embeddingDigestFnv1a, 0)

        XCTAssertLessThanOrEqual(abs(swiftOut.topConfidence - ref.id01_raw.top_confidence), 1e-5)
        XCTAssertLessThanOrEqual(abs(swiftOut.topBboxX - ref.id01_raw.top_bbox_x), 1e-5)
        XCTAssertLessThanOrEqual(abs(swiftOut.topBboxY - ref.id01_raw.top_bbox_y), 1e-5)
        XCTAssertLessThanOrEqual(abs(swiftOut.topBboxWidth - ref.id01_raw.top_bbox_w), 1e-5)
        XCTAssertLessThanOrEqual(abs(swiftOut.topBboxHeight - ref.id01_raw.top_bbox_h), 1e-5)

        // Also test native iOS ImageIO/CoreGraphics JPEG -> BGRA8 decoding path
        let jpgUrl = dir.appendingPathComponent("id01_a.jpg")
        let bgra = try decodeJpegToBgra8(jpgUrl)
        let bgraFrame = VultusFrameDescriptor(
            width: UInt32(bgra.width),
            height: UInt32(bgra.height),
            pixelFormat: .bgra8,
            yPlane: bgra.data,
            yStride: bgra.stride
        )
        let bgraOut = try engine.analyzeFrame(bgraFrame)
        XCTAssertEqual(bgraOut.uprightWidth, 400)
        XCTAssertEqual(bgraOut.uprightHeight, 614)
        XCTAssertEqual(bgraOut.facesDetected, 1)
        XCTAssertEqual(bgraOut.embeddingLen, 0)
        XCTAssertLessThanOrEqual(abs(bgraOut.topConfidence - ref.id01_raw.top_confidence), 0.02)
        // `topBbox*` is in upright pixel coordinates (400x614); cross-decoder JPEG rounding stays <= 1.0 px.
        XCTAssertLessThanOrEqual(abs(bgraOut.topBboxX - ref.id01_raw.top_bbox_x), 1.0)
        XCTAssertLessThanOrEqual(abs(bgraOut.topBboxY - ref.id01_raw.top_bbox_y), 1.0)
        XCTAssertLessThanOrEqual(abs(bgraOut.topBboxWidth - ref.id01_raw.top_bbox_w), 1.0)
        XCTAssertLessThanOrEqual(abs(bgraOut.topBboxHeight - ref.id01_raw.top_bbox_h), 1.0)
    }

    func testSyntheticNoFaceFramesNv12AndBgra8() throws {
        let dir = try testDir()
        let ref = try loadReference(dir)
        let engine = try makeEngine(dir)
        defer { engine.close() }

        let w = 320
        let h = 240
        var y = [UInt8](repeating: 0, count: w * h)
        for row in 0..<h {
            for col in 0..<w {
                y[row * w + col] = UInt8((row * 3 + col * 5) & 0xFF)
            }
        }
        var uv = [UInt8](repeating: 0, count: w * (h / 2))
        for row in 0..<(h / 2) {
            for col in 0..<w {
                uv[row * w + col] = UInt8((row * 7 + col * 11 + 64) & 0xFF)
            }
        }

        let nv12Frame = VultusFrameDescriptor(
            width: UInt32(w),
            height: UInt32(h),
            pixelFormat: .nv12,
            yuvRange: .full,
            rotation: .deg90,
            mirrored: true,
            timestampNs: 123_456,
            yPlane: Data(y),
            yStride: w,
            uPlane: Data(uv),
            uStride: w,
            uPixelStride: 2
        )
        let nv12Out = try engine.analyzeFrame(nv12Frame)
        XCTAssertEqual(nv12Out.uprightWidth, ref.synthetic_nv12.upright_width)
        XCTAssertEqual(nv12Out.uprightHeight, ref.synthetic_nv12.upright_height)
        XCTAssertEqual(nv12Out.tensorDigestFnv1a, ref.synthetic_nv12.tensor_digest_fnv1a)
        XCTAssertEqual(nv12Out.facesDetected, 0)
        XCTAssertEqual(nv12Out.embeddingLen, 0)
        XCTAssertEqual(nv12Out.embeddingDigestFnv1a, 0)

        let bgraBuf = Data(repeating: 128, count: 160 * 120 * 4)
        let bgraOut = try engine.analyzeFrame(
            VultusFrameDescriptor(
                width: 160,
                height: 120,
                pixelFormat: .bgra8,
                yPlane: bgraBuf,
                yStride: 160 * 4
            )
        )
        XCTAssertEqual(bgraOut.facesDetected, 0)
        XCTAssertEqual(bgraOut.embeddingLen, 0)
    }

    func testInvalidFrameInputsAndNoBiometricLeakInErrors() throws {
        let dir = try testDir()
        let engine = try makeEngine(dir)
        defer { engine.close() }

        let secret = Data("BIOMETRIC_SECRET_PIXEL_PAYLOAD_0xDEADBEEF".utf8)
        var paddedSecret = Data()
        for _ in 0..<4 {
            paddedSecret.append(secret)
        }

        // Insufficient bytes
        let shortFrame = VultusFrameDescriptor(
            width: 64,
            height: 64,
            pixelFormat: .rgb8,
            yPlane: paddedSecret.prefix(128),
            yStride: 64 * 3
        )
        do {
            _ = try engine.analyzeFrame(shortFrame)
            XCTFail("Esperava erro VLT_INVALID_FRAME para bytes insuficientes")
        } catch let err as VultusFfiNativeError {
            XCTAssertEqual(err.numericCode, 1001)
            XCTAssertEqual(err.code, "VLT_INVALID_FRAME")
            XCTAssertFalse(err.message.contains("BIOMETRIC_SECRET"))
            XCTAssertFalse(err.description.contains("BIOMETRIC_SECRET"))
        }

        // Invalid stride
        let bigBuf = Data(repeating: 42, count: 64 * 64 * 3)
        let badStrideFrame = VultusFrameDescriptor(
            width: 64,
            height: 64,
            pixelFormat: .rgb8,
            yPlane: bigBuf,
            yStride: 32
        )
        do {
            _ = try engine.analyzeFrame(badStrideFrame)
            XCTFail("Esperava erro VLT_INVALID_FRAME para stride inválido")
        } catch let err as VultusFfiNativeError {
            XCTAssertEqual(err.numericCode, 1001)
            XCTAssertEqual(err.code, "VLT_INVALID_FRAME")
        }

        // Invalid rotation
        let badRotFrame = VultusFrameDescriptor(
            width: 64,
            height: 64,
            pixelFormat: .rgb8,
            rawRotationDegrees: 45,
            yPlane: bigBuf,
            yStride: 64 * 3
        )
        do {
            _ = try engine.analyzeFrame(badRotFrame)
            XCTFail("Esperava erro VultusInvalidFrame para rotação 45°")
        } catch let err as VultusFfiNativeError {
            XCTAssertEqual(err.numericCode, 1001)
            XCTAssertEqual(err.code, "VLT_INVALID_FRAME")
        }
    }

    func testModelBadShaAndMissingModelErrors() throws {
        let dir = try testDir()
        let modelUrl = dir.appendingPathComponent("blaze_face_short_range.onnx")

        do {
            _ = try VultusEngine(
                blazefaceModelPath: modelUrl.path,
                blazefaceSha256Hex: String(repeating: "0", count: 64)
            )
            XCTFail("Esperava falha para SHA-256 incorreto")
        } catch let err as VultusFfiNativeError {
            XCTAssertEqual(err.numericCode, 5001)
            XCTAssertEqual(err.code, "VLT_INFERENCE_FAILED")
        }

        do {
            _ = try VultusEngine(
                blazefaceModelPath: dir.appendingPathComponent("missing_model.onnx").path,
                blazefaceSha256Hex: Self.blazefaceSha256
            )
            XCTFail("Esperava falha para modelo ausente")
        } catch let err as VultusFfiNativeError {
            XCTAssertEqual(err.numericCode, 5001)
            XCTAssertEqual(err.code, "VLT_INFERENCE_FAILED")
        }
    }

    func testLifecycleErrorRecoveryCloseConcurrencyAndDeinitCycles() throws {
        let dir = try testDir()
        let engine = try makeEngine(dir)

        // Trigger error on live engine
        let invalid = VultusFrameDescriptor(
            width: 16,
            height: 16,
            pixelFormat: .rgb8,
            yPlane: Data([1, 2, 3]),
            yStride: 48
        )
        XCTAssertThrowsError(try engine.analyzeFrame(invalid))

        // Valid call must still succeed on same engine
        let rawRgbData = try Data(contentsOf: dir.appendingPathComponent("id01_a_400x614_rgb8.bin"))
        let valid = VultusFrameDescriptor(
            width: 400,
            height: 614,
            pixelFormat: .rgb8,
            yPlane: rawRgbData,
            yStride: 400 * 3
        )
        let okRes = try engine.analyzeFrame(valid)
        XCTAssertEqual(okRes.facesDetected, 1)

        // Explicit close protects against subsequent use and double-close
        XCTAssertFalse(engine.isClosed)
        engine.close()
        XCTAssertTrue(engine.isClosed)
        engine.close()

        do {
            _ = try engine.analyzeFrame(valid)
            XCTFail("Esperava erro após close()")
        } catch let err as VultusFfiNativeError {
            XCTAssertEqual(err.numericCode, 5001)
            XCTAssertEqual(err.code, "VLT_INFERENCE_FAILED")
        }

        // Concurrent analyzeFrame + close() must not race or crash
        let concurrentEngine = try makeEngine(dir)
        let synth = VultusFrameDescriptor(
            width: 64,
            height: 64,
            pixelFormat: .rgb8,
            yPlane: Data(repeating: 120, count: 64 * 64 * 3),
            yStride: 64 * 3
        )
        let group = DispatchGroup()
        let queue = DispatchQueue(label: "vultus.ios.concurrency", attributes: .concurrent)
        for i in 0..<8 {
            group.enter()
            queue.async {
                defer { group.leave() }
                if i == 3 {
                    concurrentEngine.close()
                } else {
                    do {
                        let out = try concurrentEngine.analyzeFrame(synth)
                        XCTAssertEqual(out.facesDetected, 0)
                    } catch let err as VultusFfiNativeError {
                        XCTAssertEqual(err.numericCode, 5001)
                    } catch {
                        XCTFail("Erro inesperado em concorrência: \(error)")
                    }
                }
            }
        }
        group.wait()
        XCTAssertTrue(concurrentEngine.isClosed)

        // Multiple create -> use -> deinit cycles without explicit close()
        for _ in 0..<3 {
            try autoreleasepool {
                let scoped = try makeEngine(dir)
                let res = try scoped.analyzeFrame(synth)
                XCTAssertEqual(res.facesDetected, 0)
            }
        }
    }

    func testDataSliceOffsetsAllEightOrientationsAndZeroBufferRetention() throws {
        let dir = try testDir()
        let ref = try loadReference(dir)
        let engine = try makeEngine(dir)
        defer { engine.close() }

        let uprightW = 128
        let uprightH = 96
        let uprightRgb = makeAsymmetricRgb(width: uprightW, height: uprightH)
        XCTAssertEqual(UInt32(uprightW), ref.orientation_upright_width)
        XCTAssertEqual(UInt32(uprightH), ref.orientation_upright_height)

        let rotations: [VultusRotation] = [.deg0, .deg90, .deg180, .deg270]
        for rot in rotations {
            for mirrored in [false, true] {
                let sensor = transformUprightToSensorRgb(
                    upright: uprightRgb,
                    uprightW: uprightW,
                    uprightH: uprightH,
                    rotationDeg: rot.rawValue,
                    mirrored: mirrored
                )

                // Embed sensor bytes inside a padded Data with non-zero startIndex slice
                let prefixLen = 17
                let suffixLen = 19
                var backing = Data(repeating: 0xAA, count: prefixLen)
                backing.append(contentsOf: sensor.bytes)
                backing.append(Data(repeating: 0xBB, count: suffixLen))

                let slice = backing[prefixLen..<(prefixLen + sensor.bytes.count)]
                XCTAssertEqual(slice.startIndex, prefixLen)
                XCTAssertEqual(slice.endIndex, prefixLen + sensor.bytes.count)

                let frame = VultusFrameDescriptor(
                    width: UInt32(sensor.width),
                    height: UInt32(sensor.height),
                    pixelFormat: .rgb8,
                    rotation: rot,
                    mirrored: mirrored,
                    yPlane: slice,
                    yStride: sensor.width * 3
                )
                let pre = try VultusSDK.preprocessFrame(frame)
                XCTAssertEqual(slice.startIndex, prefixLen)
                XCTAssertEqual(slice.endIndex, prefixLen + sensor.bytes.count)
                XCTAssertEqual(pre.uprightWidth, ref.orientation_upright_width)
                XCTAssertEqual(pre.uprightHeight, ref.orientation_upright_height)
                XCTAssertEqual(pre.tensorDigestFnv1a, ref.orientation_upright_digest)

                let analyzed = try engine.analyzeFrame(frame)
                XCTAssertEqual(analyzed.tensorDigestFnv1a, ref.orientation_upright_digest)
            }
        }

        // Buffer ownership / zero retention check: overwrite buffer immediately after call
        var mutableBuf = Data(repeating: 99, count: 64 * 64 * 3)
        let ownedFrame = VultusFrameDescriptor(
            width: 64,
            height: 64,
            pixelFormat: .rgb8,
            yPlane: mutableBuf,
            yStride: 64 * 3
        )
        let first = try engine.analyzeFrame(ownedFrame)
        mutableBuf.resetBytes(in: 0..<mutableBuf.count)
        let second = try engine.analyzeFrame(
            VultusFrameDescriptor(
                width: 64,
                height: 64,
                pixelFormat: .rgb8,
                yPlane: mutableBuf,
                yStride: 64 * 3
            )
        )
        XCTAssertNotEqual(first.tensorDigestFnv1a, second.tensorDigestFnv1a)
    }
}
