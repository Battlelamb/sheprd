// swift-tools-version: 6.0
// SwiftPM resolves Git dependencies at the repository root. The app keeps
// using the local package, with exactly these sources and vector tests.
import PackageDescription

let swift = "crates/sheprd-relay/swift"
let package = Package(
    name: "RelayClient",
    platforms: [.iOS(.v16), .macOS(.v13), .watchOS(.v9), .tvOS(.v16)],
    products: [.library(name: "RelayClient", targets: ["RelayClient"])],
    targets: [
        .target(name: "RelayClient", path: "\(swift)/Sources/RelayClient"),
        .testTarget(
            name: "RelayClientTests", dependencies: ["RelayClient"],
            path: "\(swift)/Tests/RelayClientTests"
        ),
    ]
)
