import Foundation

private func nowNs() -> UInt64 {
    DispatchTime.now().uptimeNanoseconds
}

private func makeSyntheticNV21(width: Int, height: Int) -> (Data, Data) {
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
    return (Data(y), Data(uv))
}

let w: UInt32 = 1280
let h: UInt32 = 720
let (yData, uvData) = makeSyntheticNV21(width: Int(w), height: Int(h))

let validIn = UniffiFrameInput(
    width: w,
    height: h,
    pixelFormat: .nv21,
    yuvRange: .full,
    rotationDegrees: 90,
    mirrored: true,
    timestampNs: 123456789,
    yPlane: yData,
    yStride: UInt64(w),
    uPlane: uvData,
    uStride: UInt64(w),
    uPixelStride: 2,
    vPlane: Data(),
    vStride: 0,
    vPixelStride: 0
)

let resValid = try uniffiPreprocessFrame(input: validIn)
print(String(format: "PREPROCESS_VALID upright=%ux%u tensor_len=%u digest=0x%016llx",
             resValid.uprightWidth, resValid.uprightHeight,
             resValid.tensorLen, resValid.tensorDigestFnv1a))

var badStride = validIn
badStride.yStride = 640
do {
    _ = try uniffiPreprocessFrame(input: badStride)
    fatalError("expected failure on invalid stride")
} catch let UniffiProtoError.VultusError(numericCode, codeStr, _, actionableHint) {
    print("PREPROCESS_INVALID_STRIDE code=\(numericCode) str=\(codeStr) hint=\(actionableHint ?? "none")")
}

var badRot = validIn
badRot.rotationDegrees = 45
do {
    _ = try uniffiPreprocessFrame(input: badRot)
    fatalError("expected failure on invalid rotation")
} catch let UniffiProtoError.VultusError(numericCode, codeStr, _, _) {
    print("PREPROCESS_INVALID_ROT code=\(numericCode) str=\(codeStr)")
}

let warmup = 50
let iters = 300
var samplesUs = [Double](repeating: 0.0, count: iters)

for _ in 0..<warmup {
    _ = try uniffiPreprocessFrame(input: validIn)
}
for i in 0..<iters {
    let t0 = nowNs()
    _ = try uniffiPreprocessFrame(input: validIn)
    let t1 = nowNs()
    samplesUs[i] = Double(t1 - t0) / 1000.0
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

    do {
        _ = try UniffiProtoEngine.load(
            bfPath: bfPath,
            bfSha256Hex: "0000000000000000000000000000000000000000000000000000000000000000",
            sfPath: sfPath,
            sfSha256Hex: sfSha
        )
        fatalError("expected integrity error on bad SHA")
    } catch let UniffiProtoError.VultusError(numericCode, codeStr, _, _) {
        print("LOAD_BAD_SHA code=\(numericCode) str=\(codeStr)")
    }

    let eng = try UniffiProtoEngine.load(bfPath: bfPath, bfSha256Hex: bfSha, sfPath: sfPath, sfSha256Hex: sfSha)
    for _ in 0..<5 {
        _ = try eng.analyzeFrame(input: validIn)
    }
    var analyzeSamples = [Double](repeating: 0.0, count: 20)
    var resSynth = try eng.analyzeFrame(input: validIn)
    for i in 0..<20 {
        let t0 = nowNs()
        resSynth = try eng.analyzeFrame(input: validIn)
        let t1 = nowNs()
        analyzeSamples[i] = Double(t1 - t0) / 1000.0
    }
    let analyzeSorted = analyzeSamples.sorted()
    print(String(format: "ANALYZE_SYNTH faces=%u upright=%ux%u tensor_digest=0x%016llx p50_us=%.2f p95_us=%.2f",
                 resSynth.facesDetected, resSynth.uprightWidth, resSynth.uprightHeight,
                 resSynth.tensorDigestFnv1a, analyzeSorted[10], analyzeSorted[19]))

    if args.count >= 8 {
        let rgbData = try Data(contentsOf: URL(fileURLWithPath: args[5]))
        let fw = UInt32(args[6])!
        let fh = UInt32(args[7])!
        let faceIn = UniffiFrameInput(
            width: fw,
            height: fh,
            pixelFormat: .rgb8,
            yuvRange: .full,
            rotationDegrees: 0,
            mirrored: false,
            timestampNs: 999,
            yPlane: rgbData,
            yStride: UInt64(fw) * 3,
            uPlane: Data(),
            uStride: 0,
            uPixelStride: 0,
            vPlane: Data(),
            vStride: 0,
            vPixelStride: 0
        )
        let resFace = try eng.analyzeFrame(input: faceIn)
        print(String(format: "ANALYZE_FACE faces=%u conf=%.4f bbox=(%.4f,%.4f,%.4f,%.4f) emb_len=%u emb_digest=0x%016llx",
                     resFace.facesDetected, resFace.topConfidence, resFace.topBboxX, resFace.topBboxY,
                     resFace.topBboxW, resFace.topBboxH, resFace.embeddingLen, resFace.embeddingDigestFnv1a))
    }
}
