// swift-tools-version: 6.0
import PackageDescription

let package = Package(
    name: "RedstartCore",
    platforms: [
        .iOS(.v18),
    ],
    products: [
        .library(
            name: "RedstartCore",
            type: .dynamic,
            targets: ["RedstartCore"]
        ),
    ],
    targets: [
        .binaryTarget(
            name: "RedstartCoreFFI",
            path: "RedstartCoreFFI.xcframework"
        ),
        .target(
            name: "RedstartCore",
            dependencies: ["RedstartCoreFFI"],
            path: "Sources/RedstartCore",
            resources: [
                .copy("PrivacyInfo.xcprivacy"),
            ],
            linkerSettings: [
                .linkedFramework("Security"),
                .linkedFramework("SystemConfiguration"),
            ]
        ),
    ],
    swiftLanguageModes: [.v5]
)
