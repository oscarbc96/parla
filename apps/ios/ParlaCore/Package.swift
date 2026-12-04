// swift-tools-version: 6.0
import PackageDescription

// The native bindings are generated into Sources/ParlaKit and
// ParlaFFI.xcframework by `mise run mobile:ios`, so this package only describes
// how the app consumes them.
let package = Package(
    name: "ParlaKit",
    platforms: [.iOS(.v16)],
    products: [
        .library(name: "ParlaKit", targets: ["ParlaKit"])
    ],
    targets: [
        .binaryTarget(name: "ParlaFFI", path: "ParlaFFI.xcframework"),
        .target(name: "ParlaKit", dependencies: ["ParlaFFI"], path: "Sources/ParlaKit"),
    ]
)
