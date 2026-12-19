import Foundation
import VultusSDK

@main
struct ConsumerSample {
    static func main() {
        let ver = VultusSDK.version()
        precondition(ver == "0.0.0", "unexpected FFI version: \(ver)")

        let w: UInt32 = 32
        let h: UInt32 = 32
        let rgb = Data(repeating: 128, count: Int(w * h * 3))
        let frame = VultusFrameDescriptor(
            width: w,
            height: h,
            pixelFormat: .rgb8,
            yPlane: rgb,
            yStride: Int(w) * 3
        )

        do {
            let preprocessed = try VultusSDK.preprocessFrame(frame)
            precondition(preprocessed.uprightWidth == w && preprocessed.uprightHeight == h)
        } catch {
            fatalError("preprocess failed: \(error)")
        }

        do {
            _ = try VultusEngine(
                blazefaceModelPath: "/nonexistent/blaze_face_short_range.onnx",
                blazefaceSha256Hex: String(repeating: "0", count: 64)
            )
            fatalError("expected model load failure")
        } catch let err as VultusFfiNativeError {
            precondition(err.numericCode == 5001)
        } catch {
            fatalError("unexpected error: \(error)")
        }

        print("VultusSDK consumer link check OK (version=\(ver))")
    }
}
