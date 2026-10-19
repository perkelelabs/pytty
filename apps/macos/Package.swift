// swift-tools-version: 6.2
import PackageDescription

let package = Package(
    name: "Kukka",
    platforms: [.macOS(.v14)],
    products: [
        .executable(name: "Kukka", targets: ["Kukka"]),
    ],
    targets: [
        // Pure Swift, no AppKit: view-side models that are unit tested.
        .target(name: "KukkaModel"),
        // crates/kukka-ffi as a static library + C header; built by scripts/build-core.sh.
        .binaryTarget(name: "KukkaCore", path: "Frameworks/KukkaCore.xcframework"),
        .executableTarget(
            name: "Kukka",
            dependencies: ["KukkaModel", "KukkaCore"],
            swiftSettings: [.defaultIsolation(MainActor.self)],
            linkerSettings: [
                .linkedFramework("AppKit"),
                .linkedFramework("Carbon"),
                .linkedFramework("Metal"),
                .linkedFramework("QuartzCore"),
            ]
        ),
        .testTarget(name: "KukkaModelTests", dependencies: ["KukkaModel"]),
    ]
)
