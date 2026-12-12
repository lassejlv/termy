// swift-tools-version: 6.0
import PackageDescription

// Termy Next: a session-first macOS terminal built on libtermy through the
// Swift SDK in ../sdk/swift. Stage libtermy first with
// `../sdk/swift/scripts/build-libtermy.sh`, then `swift run TermyNext` or
// `scripts/bundle.sh` for a .app.
let package = Package(
    name: "TermyNext",
    platforms: [.macOS(.v14)],
    products: [
        .executable(name: "TermyNext", targets: ["TermyNext"]),
        .library(name: "TermyRemoteHost", targets: ["TermyRemoteHost"]),
    ],
    dependencies: [
        .package(path: "../sdk/swift"),
        .package(path: "../remote"),
        // Automatic updates. Keep in step with scripts/fetch-sparkle.sh, whose
        // sign_update signs the releases this version installs.
        .package(url: "https://github.com/sparkle-project/Sparkle", exact: "2.10.1"),
    ],
    targets: [
        // Layout tree, fuzzy matching and naming: no AppKit, no libtermy.
        .target(name: "TermyNextCore"),
        // Lua 5.4, vendored, for plugins (`termy.*`, and Rex's `rex.*`).
        .target(
            name: "CLua",
            exclude: ["LICENSE"],
            cSettings: [.define("LUA_USE_MACOSX"), .unsafeFlags(["-w"])]
        ),
        .executableTarget(
            name: "TermyNext",
            dependencies: [
                "TermyNextCore",
                "CLua",
                "TermyRemoteHost",
                .product(name: "TermyRemoteKit", package: "remote"),
                .product(name: "Termy", package: "swift"),
                .product(name: "TermyAppKit", package: "swift"),
                .product(name: "Sparkle", package: "Sparkle"),
            ],
            swiftSettings: [.swiftLanguageMode(.v5)]
        ),
        .target(
            name: "TermyRemoteHost",
            dependencies: [
                .product(name: "Termy", package: "swift"),
                .product(name: "TermyAppKit", package: "swift"),
                .product(name: "TermyRemoteKit", package: "remote"),
            ],
            swiftSettings: [.swiftLanguageMode(.v5)]
        ),
        .testTarget(
            name: "TermyRemoteHostTests",
            dependencies: ["TermyRemoteHost", .product(name: "Termy", package: "swift"), .product(name: "TermyRemoteKit", package: "remote")],
            swiftSettings: [.swiftLanguageMode(.v5)]
        ),
        .testTarget(
            name: "TermyNextCoreTests",
            dependencies: ["TermyNextCore"]
        ),
        .testTarget(name: "CLuaTests", dependencies: ["CLua"]),
    ]
)
