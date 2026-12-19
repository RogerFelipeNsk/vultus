// swift-tools-version: 5.9
import PackageDescription

let package = Package(
    name: "VultusSDK",
    platforms: [
        .iOS(.v16)
    ],
    products: [
        .library(
            name: "VultusSDK",
            targets: ["VultusSDK"]
        )
    ],
    targets: [
        .binaryTarget(
            name: "VultusFFI",
            path: "build/VultusFFI.xcframework"
        ),
        .target(
            name: "VultusSDK",
            dependencies: ["VultusFFI"]
        ),
        .testTarget(
            name: "VultusSDKTests",
            dependencies: ["VultusSDK"]
        )
    ]
)
