import CryptoKit
import Foundation
import RelayClient
import SheprdRemoteCore
import SheprdTunnel

/// One session to a computer through a relay, over the relay's WebSocket
/// fallback, with the end-to-end tunnel inside: the dial and its proof,
/// then the hybrid Noise handshake against the computer's pinned identity,
/// then records. The relay sees only ciphertext; a relay or anyone between
/// that is not the paired computer cannot finish the handshake.
public actor RelaySession {
    public enum Failure: Error, Equatable {
        /// The relay answered the dial with this status (`offline`, `busy`).
        case refused(String)
        /// The relay or the computer said something that is not the protocol.
        case protocolError
        case closed
    }

    let socket: URLSessionWebSocketTask
    private let transport: Tunnel.Transport
    private var decoder: Tunnel.Frame.Decoder
    private var finished = false
    private var peerClosed = false
    private var sentClose = false
    private var writing = false
    private var reading = false

    init(socket: URLSessionWebSocketTask, transport: Tunnel.Transport, decoder: Tunnel.Frame.Decoder) {
        self.socket = socket
        self.transport = transport
        self.decoder = decoder
    }

    /// Which tunnel handshake to run once the relay lets the dial through.
    public enum Handshake: Sendable {
        /// A paired phone's session, against the pinned identity.
        case session(local: Curve25519.KeyAgreement.PrivateKey, listener: Tunnel.Identity)
        /// Pairing, with the PSK from the offer's token.
        case pairing(local: Curve25519.KeyAgreement.PrivateKey, listener: Tunnel.Identity, secret: Data)
    }

    /// Dials `route` on `endpoint` with `dialKey`, then runs the tunnel's
    /// session handshake with `tunnelKey` against `listener`.
    public static func open(
        endpoint: RelayEndpoint,
        route: Data,
        dialKey: P256.Signing.PrivateKey,
        tunnelKey: Curve25519.KeyAgreement.PrivateKey,
        listener: Tunnel.Identity,
        session: URLSession = .shared
    ) async throws -> RelaySession {
        try await open(
            endpoint: endpoint, route: route, dialKey: dialKey,
            tunnel: .session(local: tunnelKey, listener: listener), session: session
        )
    }

    /// Dials `route` on `endpoint` with `dialKey`, then runs `tunnel`.
    public static func open(
        endpoint: RelayEndpoint,
        route: Data,
        dialKey: P256.Signing.PrivateKey,
        tunnel: Handshake,
        session: URLSession = .shared
    ) async throws -> RelaySession {
        guard let url = endpoint.dial(route: route) else { throw Failure.protocolError }
        let socket = session.webSocketTask(with: url)
        socket.maximumMessageSize = 2 * Tunnel.Transport.maxData + 1_024
        socket.resume()
        // A socket waiting on the relay does not hear its task cancelled;
        // cancelling the socket fails that wait.
        return try await withTaskCancellationHandler {
            try await handshake(socket, endpoint: endpoint, route: route, dialKey: dialKey, tunnel: tunnel)
        } onCancel: {
            socket.cancel(with: .goingAway, reason: nil)
        }
    }

    /// The dial and the tunnel handshake over a started `socket`, which is
    /// cancelled when either fails.
    private static func handshake(
        _ socket: URLSessionWebSocketTask,
        endpoint: RelayEndpoint,
        route: Data,
        dialKey: P256.Signing.PrivateKey,
        tunnel: Handshake
    ) async throws -> RelaySession {
        do {
            guard case let .string(challengeText) = try await socket.receive() else { throw Failure.protocolError }
            let hello = try relayStep {
                try RelayDialer.hello(challenge: challengeText, proofName: endpoint.proofName, route: route, key: dialKey)
            }
            try await socket.send(.string(hello))
            guard case let .string(statusText) = try await socket.receive() else { throw Failure.protocolError }
            let status = try relayStep { try RelayDialer.statusText(statusText) }
            guard status == "ok" else { throw Failure.refused(status) }

            let (initiator, first): (Tunnel.Initiator, Data)
            switch tunnel {
            case let .session(local, listener):
                (initiator, first) = try Tunnel.Initiator.session(local: local, listener: listener, route: route)
            case let .pairing(local, listener, secret):
                (initiator, first) = try Tunnel.Initiator.pairing(
                    local: local, listenerX25519: listener.x25519,
                    listenerFingerprint: listener.fingerprint, route: route, secret: secret
                )
            }
            try await socket.send(.data(Tunnel.Frame.encode(first)))
            var decoder = Tunnel.Frame.Decoder()
            let answer = try await nextFrame(socket: socket, decoder: &decoder)
            let (transport, _) = try initiator.finish(answer: answer)
            return RelaySession(socket: socket, transport: transport, decoder: decoder)
        } catch {
            socket.cancel(with: .goingAway, reason: nil)
            throw error
        }
    }

    /// One of the relay client's dial steps, its protocol error as this
    /// session's.
    private static func relayStep<T>(_ step: () throws -> T) throws -> T {
        do {
            return try step()
        } catch RelayDialError.protocolViolation {
            throw Failure.protocolError
        }
    }

    static func nextFrame(socket: URLSessionWebSocketTask, decoder: inout Tunnel.Frame.Decoder) async throws -> Data {
        while true {
            if let answer = try decoder.next(lengths: Tunnel.answerLength...Tunnel.answerLength) { return answer }
            switch try await socket.receive() {
            case let .data(bytes): decoder.push(bytes)
            case .string: throw Failure.protocolError
            @unknown default: throw Failure.protocolError
            }
        }
    }

    /// The next whole frame, reading the socket as needed; on the actor,
    /// so the decoder is never handed across an `await`.
    private func nextFrame() async throws -> Data {
        while true {
            guard !finished else { throw Failure.closed }
            if let frame = try decoder.next(lengths: Tunnel.Transport.recordLengths) { return frame }
            switch try await socket.receive() {
            case let .data(bytes): decoder.push(bytes)
            case .string: throw Failure.protocolError
            @unknown default: throw Failure.protocolError
            }
        }
    }

    /// Sends `data` to the computer, in as many records as it takes.
    public func send(_ data: Data) async throws {
        guard !finished, !sentClose else { throw Failure.closed }
        // The actor is reentrant across socket awaits. Keep one writer and one reader.
        guard !writing else { throw Failure.protocolError }
        writing = true
        defer { writing = false }
        do {
            var offset = data.startIndex
            while offset < data.endIndex {
                guard !finished else { throw Failure.closed }
                let end = min(offset + Tunnel.Transport.maxData, data.endIndex)
                let record = try transport.seal(Data(data[offset..<end]))
                try await socket.send(.data(Tunnel.Frame.encode(record)))
                offset = end
            }
        } catch {
            abort()
            throw error
        }
    }

    /// Only an authenticated peer close returns EOF. Writes remain possible.
    public func receive() async throws -> Data? {
        if peerClosed { return nil }
        guard !reading else { throw Failure.protocolError }
        reading = true
        defer { reading = false }
        do {
            while true {
                let frame = try await nextFrame()
                switch try transport.open(frame) {
                case let .data(bytes) where bytes.isEmpty: continue
                case let .data(bytes): return bytes
                case .closed:
                    peerClosed = true
                    return nil
                }
            }
        } catch {
            abort()
            throw error
        }
    }

    /// Local EOF: flush the close record, but keep reading the peer's reply.
    func finishSending() async throws {
        guard !finished, !sentClose else { throw Failure.closed }
        guard !writing else { throw Failure.protocolError }
        sentClose = true
        do {
            try await socket.send(.data(Tunnel.Frame.encode(transport.sealClose())))
        } catch {
            abort()
            throw error
        }
    }

    func abort() {
        finished = true
        socket.cancel(with: .goingAway, reason: nil)
    }

    /// Full teardown, including callers that did not half-close first.
    public func close() async {
        guard !finished else { return }
        if !sentClose { try? await finishSending() }
        finished = true
        socket.cancel(with: .normalClosure, reason: nil)
    }
}
