// swift-tools-version: 6.0
// The app's logic that needs no UIKit, ActivityKit, or Keychain: pairing
// links, fingerprints, base64url, session signatures, the Live Activity
// content, sealed notifications, the API's JSON, and the transcript
// reducer. It builds for macOS too, so `swift test` runs it without a
// simulator.
//
// The other targets are split the way the Rust sub-crates are. `SheprdTunnel`
// sits below Core, since a saved relay record checks the identity it pins;
// the rest sit above it and depend on `SheprdRemoteCore`, never the other
// way. Only the app links those, not the widgets, watch, or extensions,
// which need Core alone.
//
// - `SheprdFleetLog`: the phone's own copy of the fleet log, replayed and
//   checked by the Rust `sheprd-fleet-ffi` crate the app links as
//   `SheprdFleetFFI` (`ios/tools/build-fleet-ffi.sh` builds it first), and
//   its sync with any computer of the fleet.
// - `SheprdGitHub`: the phone's own GitHub client: hosts, leased and
//   signed-in tokens, the REST and GraphQL reads, pull requests, checks, and
//   their logs.
// - `SheprdNearby`: nearby pairing's exchange, framing, short code, and the
//   Bluetooth sightings it scans; the radio itself stays in the app.
// - `SheprdRelay`: reaching a computer through Sheprd relays: endpoints,
//   sessions, the local proxy, racing, nearness, and the saved list. The
//   relay protocol itself (proofs, the dial's messages) comes from the
//   relay's own Swift client, `RelayClient`, in `crates/sheprd-relay/swift`.
// - `SheprdTerminal`: a terminal tab's input and selection: keys, echo,
//   composition, dictation, handles, cells, and waiting; and the Labs
//   renderer's emulator, `TermEmulator`, on upstream libghostty-vt
//   (`ios/tools/build-ghostty-vt.sh` builds `GhosttyVT.xcframework`). That
//   framework is optional: without it the package still builds and
//   `TermEmulator.isAvailable` is false.
// - `SheprdTunnel`: the end-to-end tunnel inside a relay stream, checked
//   against the Rust `sheprd-tunnel` crate's vectors.
// - `SheprdVoice`: voice commands: the parser, names, plan, drafts, and
//   follow-ups.

import Foundation
import PackageDescription

/// The relay's own Swift client; SwiftPM names a path package by its folder.
let relayClient: Target.Dependency = .product(name: "RelayClient", package: "swift")

/// libghostty-vt, linked only once `ios/tools/build-ghostty-vt.sh` built it,
/// so a checkout without Zig still builds and tests. CI's iOS job builds it
/// (cached by the pinned commit) and also builds this package without it.
let ghosttyVT = FileManager.default.fileExists(
    atPath: Context.packageDirectory + "/Frameworks/GhosttyVT.xcframework/Info.plist"
)
let ghosttyTargets: [Target] = ghosttyVT
    ? [.binaryTarget(name: "GhosttyVT", path: "Frameworks/GhosttyVT.xcframework")]
    : []
/// The emulator's simdutf is C++, so its users link the C++ runtime.
let terminalDependencies: [Target.Dependency] = ["SheprdRemoteCore"] + (ghosttyVT ? ["GhosttyVT"] : [])
let terminalLinker: [LinkerSetting] = ghosttyVT ? [.linkedLibrary("c++")] : []

let package = Package(
    name: "SheprdRemoteCore",
    platforms: [.iOS("26.0"), .macOS("26.0"), .watchOS("26.0")],
    products: [
        // keep-sorted start
        .library(name: "SheprdFleetLog", targets: ["SheprdFleetLog"]),
        .library(name: "SheprdGitHub", targets: ["SheprdGitHub"]),
        .library(name: "SheprdNearby", targets: ["SheprdNearby"]),
        .library(name: "SheprdRelay", targets: ["SheprdRelay"]),
        .library(name: "SheprdRemoteCore", targets: ["SheprdRemoteCore"]),
        .library(name: "SheprdTerminal", targets: ["SheprdTerminal"]),
        .library(name: "SheprdTunnel", targets: ["SheprdTunnel"]),
        .library(name: "SheprdVoice", targets: ["SheprdVoice"]),
        // keep-sorted end
    ],
    dependencies: [
        .package(path: "../../crates/sheprd-relay/swift"),
    ],
    targets: [
        // keep-sorted start
        .binaryTarget(name: "SheprdFleetFFI", path: "Frameworks/SheprdFleetFFI.xcframework"),
        .target(name: "SheprdFleetLog", dependencies: ["SheprdFleetFFI", "SheprdRemoteCore"]),
        .target(name: "SheprdGitHub", dependencies: ["SheprdRemoteCore"], resources: [.copy("Projects")]),
        .target(name: "SheprdNearby", dependencies: ["SheprdRemoteCore"]),
        .target(name: "SheprdRelay", dependencies: ["SheprdRemoteCore", "SheprdTunnel", relayClient]),
        .target(name: "SheprdRemoteCore", dependencies: ["SheprdTunnel"]),
        .target(name: "SheprdTerminal", dependencies: terminalDependencies, linkerSettings: terminalLinker),
        .target(name: "SheprdTunnel"),
        .target(name: "SheprdVoice", dependencies: ["SheprdRemoteCore"]),
        // keep-sorted end
    ] + ghosttyTargets + [
        // keep-sorted start
        .testTarget(
            name: "SheprdFleetLogTests",
            dependencies: ["SheprdFleetLog", "SheprdRemoteCore"],
            resources: [.copy("Fixtures")]
        ),
        .testTarget(
            name: "SheprdGitHubTests",
            dependencies: ["SheprdGitHub", "SheprdRemoteCore"],
            resources: [.copy("Fixtures")]
        ),
        .testTarget(
            name: "SheprdNearbyTests",
            dependencies: ["SheprdNearby", "SheprdRemoteCore"],
            resources: [.copy("Fixtures")]
        ),
        .testTarget(
            name: "SheprdRelayTests",
            dependencies: ["SheprdRelay", "SheprdRemoteCore", "SheprdTunnel"],
            resources: [.copy("Fixtures")]
        ),
        .testTarget(
            name: "SheprdRemoteCoreTests",
            dependencies: ["SheprdRemoteCore"],
            resources: [.copy("Fixtures")]
        ),
        .testTarget(
            name: "SheprdTerminalTests",
            dependencies: ["SheprdRemoteCore", "SheprdTerminal"],
            resources: [.copy("Fixtures")]
        ),
        .testTarget(
            name: "SheprdTunnelTests",
            dependencies: ["SheprdTunnel"],
            resources: [.copy("Fixtures")]
        ),
        .testTarget(
            name: "SheprdVoiceTests",
            dependencies: ["SheprdRemoteCore", "SheprdVoice"],
            resources: [.copy("Fixtures")]
        ),
        // keep-sorted end
    ]
)
