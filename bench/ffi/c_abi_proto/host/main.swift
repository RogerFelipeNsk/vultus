import Foundation

private func nowNs() -> UInt64 {
    DispatchTime.now().uptimeNanoseconds
}

private func makeSyntheticNV21(width: Int, height: Int) -> ([UInt8], [UInt8]) {
    var y = [UInt8](repeating: 0, count: width * height)
    for row in 0..<height {
        for col in 0..<width {
            y[row * width + col] = UInt8((row * 3 + col * 5) & 0xFF)
        }
    }
    let uvRows = height / 2
    let uvCols = width
    var uv = [UInt8](repeating: 0, count: uvRows * uvCols)
    for row in 0..<uvRows {
        for col in 0..<uvCols {
            uv[row * uvCols + col] = UInt8((row * 7 + col * 11 + 64) & 0xFF)
        }
    }
    return (y, uv)
}

private func callPreprocess(
    y: [UInt8],
    uv: [UInt8],
    width: UInt32,
    height: UInt32,
    yStride: Int,
    rotation: UInt16,
    mirrored: Bool
) -> (Int32, VultusFrameResult, VultusProtoError) {
    var res = VultusFrameResult()
    var err = VultusProtoError()
    let rc: Int32 = y.withUnsafeBufferPointer { yBuf in
        uv.withUnsafeBufferPointer { uvBuf in
            var input = VultusFrameInput(
                width: width,
                height: height,
                pixel_format: VULTUS_PIXEL_NV21.rawValue,
                yuv_range: VULTUS_YUV_FULL.rawValue,
                rotation_degrees: rotation,
                mirrored: mirrored,
                timestamp_ns: 123456789,
                y_ptr: yBuf.baseAddress,
                y_len: yBuf.count,
                y_stride: yStride,
                u_ptr: uvBuf.baseAddress,
                u_len: uvBuf.count,
                u_stride: Int(width),
                u_pixel_stride: 2,
                v_ptr: nil,
                v_len: 0,
                v_stride: 0,
                v_pixel_stride: 0
            )
            return vultus_proto_preprocess_frame(&input, &res, &err)
        }
    }
    return (rc, res, err)
}

let w: UInt32 = 1280
let h: UInt32 = 720
let (yBuf, uvBuf) = makeSyntheticNV21(width: Int(w), height: Int(h))

let (rcValid, resValid, errValid) = callPreprocess(
    y: yBuf, uv: uvBuf, width: w, height: h, yStride: Int(w), rotation: 90, mirrored: true
)
if rcValid != 0 {
    var e = errValid
    vultus_proto_error_free(&e)
    fatalError("valid preprocess failed")
}
print(String(format: "PREPROCESS_VALID upright=%ux%u tensor_len=%u digest=0x%016llx",
             resValid.upright_width, resValid.upright_height,
             resValid.tensor_len, resValid.tensor_digest_fnv1a))

var (rcBadStride, _, errBadStride) = callPreprocess(
    y: yBuf, uv: uvBuf, width: w, height: h, yStride: 640, rotation: 90, mirrored: true
)
precondition(rcBadStride != 0)
let codeStr = errBadStride.code_str.map { String(cString: $0) } ?? ""
let hintStr = errBadStride.actionable_hint.map { String(cString: $0) } ?? "none"
print("PREPROCESS_INVALID_STRIDE code=\(errBadStride.numeric_code) str=\(codeStr) hint=\(hintStr)")
vultus_proto_error_free(&errBadStride)

var (rcBadRot, _, errBadRot) = callPreprocess(
    y: yBuf, uv: uvBuf, width: w, height: h, yStride: Int(w), rotation: 45, mirrored: true
)
precondition(rcBadRot != 0)
let rotCodeStr = errBadRot.code_str.map { String(cString: $0) } ?? ""
print("PREPROCESS_INVALID_ROT code=\(errBadRot.numeric_code) str=\(rotCodeStr)")
vultus_proto_error_free(&errBadRot)

let warmup = 50
let iters = 300
var samplesUs = [Double](repeating: 0.0, count: iters)

yBuf.withUnsafeBufferPointer { yPtr in
    uvBuf.withUnsafeBufferPointer { uvPtr in
        var input = VultusFrameInput(
            width: w,
            height: h,
            pixel_format: VULTUS_PIXEL_NV21.rawValue,
            yuv_range: VULTUS_YUV_FULL.rawValue,
            rotation_degrees: 90,
            mirrored: true,
            timestamp_ns: 123456789,
            y_ptr: yPtr.baseAddress,
            y_len: yPtr.count,
            y_stride: Int(w),
            u_ptr: uvPtr.baseAddress,
            u_len: uvPtr.count,
            u_stride: Int(w),
            u_pixel_stride: 2,
            v_ptr: nil,
            v_len: 0,
            v_stride: 0,
            v_pixel_stride: 0
        )
        var res = VultusFrameResult()
        var err = VultusProtoError()
        for _ in 0..<warmup {
            _ = vultus_proto_preprocess_frame(&input, &res, &err)
        }
        for i in 0..<iters {
            let t0 = nowNs()
            let rc = vultus_proto_preprocess_frame(&input, &res, &err)
            let t1 = nowNs()
            precondition(rc == 0)
            samplesUs[i] = Double(t1 - t0) / 1000.0
        }
    }
}

let sorted = samplesUs.sorted()
let mean = samplesUs.reduce(0.0, +) / Double(iters)
print(String(format: "BENCH_PREPROCESS_US p50=%.2f p95=%.2f mean=%.2f",
             sorted[iters / 2], sorted[Int(Double(iters) * 0.95)], mean))

let args = CommandLine.arguments
if args.count >= 5 {
    let bfPath = args[1]
    let bfSha = args[2]
    let sfPath = args[3]
    let sfSha = args[4]

    var badEng: OpaquePointer? = nil
    var badErr = VultusProtoError()
    let rcBadSha = bfPath.withCString { bfp in
        sfPath.withCString { sfp in
            sfSha.withCString { sfs in
                "0000000000000000000000000000000000000000000000000000000000000000".withCString { bad in
                    vultus_proto_engine_create(bfp, bad, sfp, sfs, &badEng, &badErr)
                }
            }
        }
    }
    precondition(rcBadSha != 0)
    let badShaStr = badErr.code_str.map { String(cString: $0) } ?? ""
    print("LOAD_BAD_SHA code=\(badErr.numeric_code) str=\(badShaStr)")
    vultus_proto_error_free(&badErr)

    var eng: OpaquePointer? = nil
    var engErr = VultusProtoError()
    let rcEng = bfPath.withCString { bfp in
        bfSha.withCString { bfs in
            sfPath.withCString { sfp in
                sfSha.withCString { sfs in
                    vultus_proto_engine_create(bfp, bfs, sfp, sfs, &eng, &engErr)
                }
            }
        }
    }
    if rcEng != 0 || eng == nil {
        vultus_proto_error_free(&engErr)
        fatalError("engine create failed")
    }
    defer { vultus_proto_engine_destroy(eng) }

    var resSynth = VultusFrameResult()
    var errSynth = VultusProtoError()
    var analyzeSamples = [Double](repeating: 0.0, count: 20)
    let rcSynth: Int32 = yBuf.withUnsafeBufferPointer { yPtr in
        uvBuf.withUnsafeBufferPointer { uvPtr in
            var input = VultusFrameInput(
                width: w, height: h,
                pixel_format: VULTUS_PIXEL_NV21.rawValue, yuv_range: VULTUS_YUV_FULL.rawValue,
                rotation_degrees: 90, mirrored: true, timestamp_ns: 123456789,
                y_ptr: yPtr.baseAddress, y_len: yPtr.count, y_stride: Int(w),
                u_ptr: uvPtr.baseAddress, u_len: uvPtr.count, u_stride: Int(w), u_pixel_stride: 2,
                v_ptr: nil, v_len: 0, v_stride: 0, v_pixel_stride: 0
            )
            for _ in 0..<5 {
                let rc = vultus_proto_analyze_frame(eng, &input, &resSynth, &errSynth)
                if rc != 0 { return rc }
            }
            for i in 0..<20 {
                let t0 = nowNs()
                let rc = vultus_proto_analyze_frame(eng, &input, &resSynth, &errSynth)
                let t1 = nowNs()
                if rc != 0 { return rc }
                analyzeSamples[i] = Double(t1 - t0) / 1000.0
            }
            return 0
        }
    }
    precondition(rcSynth == 0)
    let analyzeSorted = analyzeSamples.sorted()
    print(String(format: "ANALYZE_SYNTH faces=%u upright=%ux%u tensor_digest=0x%016llx p50_us=%.2f p95_us=%.2f",
                 resSynth.faces_detected, resSynth.upright_width, resSynth.upright_height,
                 resSynth.tensor_digest_fnv1a, analyzeSorted[10], analyzeSorted[19]))

    if args.count >= 8 {
        let rgbData = try Data(contentsOf: URL(fileURLWithPath: args[5]))
        let fw = UInt32(args[6])!
        let fh = UInt32(args[7])!
        let rgbBytes = [UInt8](rgbData)
        var resFace = VultusFrameResult()
        var errFace = VultusProtoError()
        let rcFace: Int32 = rgbBytes.withUnsafeBufferPointer { rPtr in
            var input = VultusFrameInput(
                width: fw, height: fh,
                pixel_format: VULTUS_PIXEL_RGB8.rawValue, yuv_range: VULTUS_YUV_FULL.rawValue,
                rotation_degrees: 0, mirrored: false, timestamp_ns: 999,
                y_ptr: rPtr.baseAddress, y_len: rPtr.count, y_stride: Int(fw) * 3,
                u_ptr: nil, u_len: 0, u_stride: 0, u_pixel_stride: 0,
                v_ptr: nil, v_len: 0, v_stride: 0, v_pixel_stride: 0
            )
            return vultus_proto_analyze_frame(eng, &input, &resFace, &errFace)
        }
        precondition(rcFace == 0)
        print(String(format: "ANALYZE_FACE faces=%u conf=%.4f bbox=(%.4f,%.4f,%.4f,%.4f) emb_len=%u emb_digest=0x%016llx",
                     resFace.faces_detected, resFace.top_confidence, resFace.top_bbox_x, resFace.top_bbox_y,
                     resFace.top_bbox_w, resFace.top_bbox_h, resFace.embedding_len, resFace.embedding_digest_fnv1a))
    }
}
