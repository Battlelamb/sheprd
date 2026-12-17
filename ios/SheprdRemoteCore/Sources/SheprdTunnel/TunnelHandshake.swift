import CryptoKit
import Foundation
import Synchronization

/// The end-to-end tunnel inside a relay stream, the dialer's side: the same
/// protocol as the daemon's `sheprd-tunnel` crate, which writes the vectors
/// `TunnelTests` checks this against. A relay sees every byte it joins;
/// this is what keeps it from reading, changing, or posing as either side
/// (`docs/relay-plan.md`, End-to-end encryption).
public enum Tunnel {
    public static let version: UInt8 = 1
    static let prologueTag = Data("sheprd-tunnel/v1\0".utf8)
    static let fingerprintContext = Data("sheprd-tunnel/identity/v1\0".utf8)
    static let pairingSalt = Data("sheprd-tunnel/pairing/v1".utf8)
    static let codeSalt = Data("sheprd-tunnel/pairing-code/v1".utf8)
    public static let x25519Length = 32
    public static let answerLength = x25519Length + 1 + Noise.tagLength
    public static let mlkemPublicLength = 1_184
    public static let mlkemCiphertextLength = 1_088
    public static let identityLength = x25519Length + mlkemPublicLength

    public enum Failure: Error, Equatable {
        case identity
        case malformed
        case handshake
        case record
        case frameTooLong
        case closed
    }

    enum Mode: UInt8 {
        case session = 1
        case pairing = 2
    }

    /// Providers may reject a low-order point or return an all-zero secret.
    private static func agree(_ key: Curve25519.KeyAgreement.PrivateKey, with bytes: Data) throws -> Data {
        do {
            let remote = try Curve25519.KeyAgreement.PublicKey(rawRepresentation: bytes)
            let secret = try key.sharedSecretFromKeyAgreement(with: remote).data
            guard secret.reduce(0, |) != 0 else { throw Failure.identity }
            return secret
        } catch {
            throw Failure.identity
        }
    }

    /// A listener's public keys, pinned at pairing: X25519 for Noise, and
    /// ML-KEM-768 for the hybrid.
    public struct Identity: Equatable, Sendable {
        public let x25519: Data
        public let mlkem: Data

        public init(bytes: Data) throws {
            guard bytes.count == Tunnel.identityLength else { throw Failure.identity }
            let x25519 = Data(bytes.prefix(Tunnel.x25519Length))
            let mlkem = Data(bytes.suffix(Tunnel.mlkemPublicLength))
            guard (try? MLKEM768.PublicKey(rawRepresentation: mlkem)) != nil else { throw Failure.identity }
            _ = try Tunnel.agree(.init(), with: x25519)
            self.x25519 = x25519
            self.mlkem = mlkem
        }

        public var bytes: Data { x25519 + mlkem }

        /// The SHA-256 the QR carries and every prologue binds.
        public var fingerprint: Data {
            Data(SHA256.hash(data: Tunnel.fingerprintContext + x25519 + mlkem))
        }
    }

    static func prologue(_ mode: Mode, route: Data, listener: Data) -> Data {
        prologueTag + Data([version, mode.rawValue]) + route + listener
    }

    /// The pairing handshake's PSK, from the QR's secret.
    public static func pairingPSK(secret: Data) -> Data {
        HKDF<SHA256>.deriveKey(
            inputKeyMaterial: SymmetricKey(data: secret),
            salt: pairingSalt,
            info: Data("psk".utf8),
            outputByteCount: 32
        ).data
    }

    /// The six-digit code both screens show when pairing.
    public static func pairingCode(handshakeHash: Data) -> UInt32 {
        let bytes = HKDF<SHA256>.deriveKey(
            inputKeyMaterial: SymmetricKey(data: handshakeHash),
            salt: codeSalt,
            info: Data("code".utf8),
            outputByteCount: 4
        ).data
        let value = bytes.reduce(UInt32(0)) { ($0 << 8) | UInt32($1) }
        return value % 1_000_000
    }

    /// An ML-KEM-768 ciphertext and the shared secret in it.
    typealias Encapsulation = (ciphertext: Data, shared: Data)

    /// The dialer's side of the handshake, between its first message and
    /// the listener's answer.
    public final class Initiator: Sendable {
        private let pending: Mutex<Noise.SymmetricState?>
        private let ephemeral: Curve25519.KeyAgreement.PrivateKey
        private let local: Curve25519.KeyAgreement.PrivateKey
        private let psk: Data

        private init(state: Noise.SymmetricState, ephemeral: Curve25519.KeyAgreement.PrivateKey,
                     local: Curve25519.KeyAgreement.PrivateKey, psk: Data) {
            pending = Mutex(state)
            self.ephemeral = ephemeral
            self.local = local
            self.psk = psk
        }

        /// Dials a paired listener whose `identity` was pinned at pairing,
        /// on `route`. Returns the first message to send.
        public static func session(
            local: Curve25519.KeyAgreement.PrivateKey,
            listener identity: Identity,
            route: Data
        ) throws -> (Initiator, Data) {
            try session(local: local, listener: identity, route: route, ephemeral: .init())
        }

        // Only the vector tests supply fixed randomness.
        static func session(
            local: Curve25519.KeyAgreement.PrivateKey,
            listener identity: Identity,
            route: Data,
            ephemeral: Curve25519.KeyAgreement.PrivateKey,
            encapsulate: ((MLKEM768.PublicKey) throws -> Encapsulation)? = nil
        ) throws -> (Initiator, Data) {
            let key = try MLKEM768.PublicKey(rawRepresentation: identity.mlkem)
            let encapsulated: Encapsulation
            if let encapsulate {
                encapsulated = try encapsulate(key)
            } else {
                let result = try key.encapsulate()
                encapsulated = (result.encapsulated, result.sharedSecret.data)
            }
            let prologue = Tunnel.prologue(.session, route: route, listener: identity.fingerprint)
            return try start(
                local: local, listener: identity.x25519, prologue: prologue, ephemeral: ephemeral,
                psk: encapsulated.shared, payload: Data([Tunnel.version]) + encapsulated.ciphertext
            )
        }

        /// Pairs with a listener known only by the QR: its X25519 key, its
        /// identity's fingerprint, its route, and the pairing secret.
        public static func pairing(
            local: Curve25519.KeyAgreement.PrivateKey,
            listenerX25519: Data,
            listenerFingerprint: Data,
            route: Data,
            secret: Data
        ) throws -> (Initiator, Data) {
            try pairing(local: local, listenerX25519: listenerX25519, listenerFingerprint: listenerFingerprint,
                        route: route, secret: secret, ephemeral: .init())
        }

        static func pairing(
            local: Curve25519.KeyAgreement.PrivateKey,
            listenerX25519: Data,
            listenerFingerprint: Data,
            route: Data,
            secret: Data,
            ephemeral: Curve25519.KeyAgreement.PrivateKey
        ) throws -> (Initiator, Data) {
            let prologue = Tunnel.prologue(.pairing, route: route, listener: listenerFingerprint)
            return try start(
                local: local, listener: listenerX25519, prologue: prologue, ephemeral: ephemeral,
                psk: Tunnel.pairingPSK(secret: secret), payload: Data([Tunnel.version])
            )
        }

        /// `-> e, es, s, ss` with `payload`, after the pre-message `<- s`.
        private static func start(
            local: Curve25519.KeyAgreement.PrivateKey,
            listener: Data,
            prologue: Data,
            ephemeral: Curve25519.KeyAgreement.PrivateKey,
            psk: Data,
            payload: Data
        ) throws -> (Initiator, Data) {
            var state = Noise.SymmetricState()
            state.mixHash(prologue)
            state.mixHash(listener)
            let ephemeralPublic = ephemeral.publicKey.rawRepresentation
            var message = ephemeralPublic
            state.mixHash(ephemeralPublic)
            // A PSK pattern also mixes `e` into the key.
            state.mixKey(ephemeralPublic)
            state.mixKey(try Tunnel.agree(ephemeral, with: listener))
            message += try state.encryptAndHash(local.publicKey.rawRepresentation)
            state.mixKey(try Tunnel.agree(local, with: listener))
            message += try state.encryptAndHash(payload)
            return (Initiator(state: state, ephemeral: ephemeral, local: local, psk: psk), message)
        }

        /// Reads the listener's answer, `<- e, ee, se, psk`: the tunnel,
        /// and the handshake's hash (for `pairingCode`).
        public func finish(answer: Data) throws -> (Transport, Data) {
            // Take the state before even checking the length: failure consumes it too.
            var state = try pending.withLock { pending in
                guard let state = pending else { throw Failure.closed }
                pending = nil
                return state
            }
            guard answer.count == Tunnel.answerLength else { throw Failure.malformed }
            let remoteEphemeralBytes = Data(answer.prefix(Tunnel.x25519Length))
            state.mixHash(remoteEphemeralBytes)
            state.mixKey(remoteEphemeralBytes)
            state.mixKey(try Tunnel.agree(ephemeral, with: remoteEphemeralBytes))
            state.mixKey(try Tunnel.agree(local, with: remoteEphemeralBytes))
            state.mixKeyAndHash(psk)
            let payload: Data
            do {
                payload = try state.decryptAndHash(Data(answer.dropFirst(Tunnel.x25519Length)))
            } catch {
                throw Failure.handshake
            }
            guard payload == Data([Tunnel.version]) else { throw Failure.malformed }
            let (send, receive) = state.split()
            return (Transport(send: send, receive: receive), state.hash)
        }
    }
}
