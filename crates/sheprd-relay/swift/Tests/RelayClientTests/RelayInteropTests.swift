#if os(macOS)
import CryptoKit
import Foundation
import Testing
@testable import RelayClient

/// Use the same loopback fixture as the TypeScript and Kotlin suites.
@Test(.enabled(if: ProcessInfo.processInfo.environment["RELAY_FIXTURE"] != nil))
func rustPeerDeliversQueuedBytesBeforeEOF() async throws {
    let path = try #require(ProcessInfo.processInfo.environment["RELAY_FIXTURE"])
    let key = P256.Signing.PrivateKey()
    let peer = Process()
    let output = Pipe()
    peer.executableURL = URL(fileURLWithPath: path)
    peer.arguments = [Base64URL.encode(key.publicKey.compressedRepresentation), "close"]
    peer.standardOutput = output
    try peer.run()
    defer { if peer.isRunning { peer.terminate() } }
    var lines = output.fileHandleForReading.bytes.lines.makeAsyncIterator()
    let line = try await lines.next()
    let fields = try #require(line).split(separator: " ")
    try #require(fields.count == 2)
    let endpoint = try RelayAddress(String(fields[0]))
    let route = try #require(Base64URL.decode(String(fields[1])))
    let connection = try await RelayDialer(address: endpoint).dial(route: route, key: key)
    let message = Data("loopback".utf8)
    try await connection.sendMessage(message)
    let reply = try await connection.receiveMessage()
    #expect(reply == message)
    let end = try await connection.receive()
    #expect(end == nil)
    await connection.close()
}
#endif
