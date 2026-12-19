// swift-tools-version: 6.2
import PackageDescription

let package = Package(
    name: "PyTTY",
    platforms: [.macOS(.v14)],
    products: [
        .executable(name: "PyTTY", targets: ["PyTTY"]),
    ],
    targets: [
        // Pure Swift, no AppKit: view-side models that are unit tested.
        .target(name: "PyTTYModel"),
        // crates/pytty-ffi as a static library + C header; built by scripts/build-core.sh.
        .binaryTarget(name: "PyTTYCore", path: "Frameworks/PyTTYCore.xcframework"),
        .executableTarget(
            name: "PyTTY",
            dependencies: ["PyTTYModel", "PyTTYCore"],
            swiftSettings: [.defaultIsolation(MainActor.self)],
            linkerSettings: [
                .linkedFramework("AppKit"),
                .linkedFramework("Carbon"),
                .linkedFramework("Metal"),
                .linkedFramework("QuartzCore"),
            ]
        ),
        .testTarget(name: "PyTTYModelTests", dependencies: ["PyTTYModel"]),
    ]
)
