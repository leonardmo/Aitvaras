// swift-tools-version: 6.2
// The Mac app's code, as a package so it builds and tests without the Xcode
// project (`swift test` here). The app target in ../project.yml is only the
// entry point and resources.

import Foundation
import PackageDescription

// The core's static library, built by scripts/core-bindings.sh.
let rustLibrary = URL(fileURLWithPath: #filePath)
    .deletingLastPathComponent()
    .appendingPathComponent("../.build-rust")
    .standardized.path

let package = Package(
    name: "AitvarasMac",
    platforms: [.macOS("27.0")],
    products: [
        .library(name: "AitvarasMacUI", targets: ["AitvarasMacUI"]),
        // Only for scripts/test-mac-update.sh; not part of the app.
        .executable(name: "aitvaras-update-harness", targets: ["AitvarasUpdateHarness"]),
    ],
    dependencies: [
        // LaTeX math drawn natively with CoreText, no WebView (#203).
        .package(url: "https://github.com/mgriebling/SwiftMath.git", from: "1.8.0"),
        // Signed one-button updates from GitHub Releases (D32, #148).
        .package(url: "https://github.com/sparkle-project/Sparkle.git", from: "2.11.0"),
    ],
    targets: [
        // C headers of the generated bindings, one module each.
        .systemLibrary(name: "aitvaras_ffiFFI", path: "Sources/aitvaras_ffiFFI"),
        .systemLibrary(name: "aitvaras_viewmodelsFFI", path: "Sources/aitvaras_viewmodelsFFI"),
        // The generated Swift bindings (Generated/) and the thin Swift side
        // of the screen protocol: list adapters and the notifier.
        .target(
            name: "AitvarasCore",
            dependencies: ["aitvaras_ffiFFI", "aitvaras_viewmodelsFFI"],
            linkerSettings: [
                .unsafeFlags(["-L", rustLibrary]),
                .linkedLibrary("aitvaras_ffi"),
            ]
        ),
        // Tokens generated from design/tokens (a symlink, so there is one
        // source of truth).
        .target(name: "AitvarasTokens", path: "Sources/AitvarasTokens"),
        // Screens: sidebar, approval cards, the activity list.
        .target(
            name: "AitvarasMacUI",
            dependencies: [
                "AitvarasCore", "AitvarasTokens", .product(name: "SwiftMath", package: "SwiftMath"),
                "AitvarasUpdates",
            ],
            // The dragon mark (a symlink to design/catalog/assets/dragon).
            resources: [.copy("Resources/Dragon")]),
        // One-button signed updates through Sparkle (D32, #148), apart
        // from the core so the update tests run it on its own.
        .target(name: "AitvarasUpdates", dependencies: [.product(name: "Sparkle", package: "Sparkle")]),
        .executableTarget(name: "AitvarasUpdateHarness", dependencies: ["AitvarasUpdates"]),
        .testTarget(
            name: "AitvarasMacUITests", dependencies: ["AitvarasMacUI", "AitvarasCore", "AitvarasTokens", "AitvarasUpdates"],
            // Reference screenshots, read from the source folder.
            exclude: ["Snapshots"]),
    ]
)
