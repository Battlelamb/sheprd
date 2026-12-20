import Foundation

/// Structured error surfaced from `crates/sheprd-ssh` through `sheprd-fleet-ffi`.
public struct SshInstallerError: Error, LocalizedError, Equatable, Sendable {
    public let code: String
    public let message: String

    public init(code: String, message: String) {
        self.code = code
        self.message = message
    }

    public var errorDescription: String? { message }
}

/// Validated SSH destination (`user@host[:port]`).
public struct SshTarget: Codable, Equatable, Hashable, Sendable {
    public let user: String
    public let host: String
    public let port: UInt16

    public init(user: String, host: String, port: UInt16 = 22) {
        self.user = user
        self.host = host
        self.port = port
    }

    /// Canonical `host` or `host:port` key used for TOFU known-hosts pinning.
    public var hostKeyID: String {
        let lower = host.lowercased()
        if port == 22 { return lower }
        if lower.contains(":") { return "[\(lower)]:\(port)" }
        return "\(lower):\(port)"
    }

    /// Human-readable `user@host` (with `:port` when non-default).
    public var displaySpec: String {
        if port == 22 { return "\(user)@\(host)" }
        if host.contains(":") { return "\(user)@[\(host)]:\(port)" }
        return "\(user)@\(host):\(port)"
    }

    /// Parses `user@host`, `user@host:port`, `ssh://user@host:port`, or `user@[::1]:2222`.
    public static func parse(_ raw: String, fallbackUser: String? = nil) throws -> SshTarget {
        var body = raw.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !body.isEmpty else {
            throw SshInstallerError(code: "invalid_target", message: "Enter a host address.")
        }
        if body.hasPrefix("ssh://") {
            body = String(body.dropFirst("ssh://".count))
        }
        while body.hasSuffix("/") { body.removeLast() }

        let userPart: String
        let hostPort: String
        if let at = body.lastIndex(of: "@") {
            userPart = String(body[..<at]).trimmingCharacters(in: .whitespaces)
            hostPort = String(body[body.index(after: at)...]).trimmingCharacters(in: .whitespaces)
        } else {
            userPart = (fallbackUser ?? "").trimmingCharacters(in: .whitespaces)
            hostPort = body
        }

        let (host, port) = try splitHostPort(hostPort)
        guard !userPart.isEmpty, userPart.count <= 128, !userPart.hasPrefix("-") else {
            throw SshInstallerError(code: "invalid_target", message: "Enter an SSH username (e.g. user@host).")
        }
        guard !host.isEmpty, host.count <= 253, !host.hasPrefix("-") else {
            throw SshInstallerError(code: "invalid_target", message: "Enter a valid hostname or IP address.")
        }
        let forbidden = CharacterSet.whitespacesAndNewlines
            .union(.controlCharacters)
            .union(CharacterSet(charactersIn: "/\\'\"`$&;|<>"))
        guard userPart.rangeOfCharacter(from: forbidden.union(CharacterSet(charactersIn: "@"))) == nil,
              host.rangeOfCharacter(from: forbidden) == nil
        else {
            throw SshInstallerError(code: "invalid_target", message: "Target contains unsupported characters.")
        }
        return SshTarget(user: userPart, host: host, port: port)
    }

    private static func splitHostPort(_ input: String) throws -> (String, UInt16) {
        if input.hasPrefix("[") {
            guard let close = input.firstIndex(of: "]") else {
                throw SshInstallerError(code: "invalid_target", message: "Unclosed IPv6 bracket.")
            }
            let host = String(input[input.index(after: input.startIndex)..<close])
            let tail = String(input[input.index(after: close)...])
            if tail.isEmpty { return (host, 22) }
            guard tail.hasPrefix(":"), let port = UInt16(tail.dropFirst()), port > 0 else {
                throw SshInstallerError(code: "invalid_target", message: "Invalid SSH port.")
            }
            return (host, port)
        }
        let colons = input.filter { $0 == ":" }.count
        if colons > 1 { return (input, 22) }
        if colons == 1, let idx = input.lastIndex(of: ":") {
            let host = String(input[..<idx])
            let portStr = String(input[input.index(after: idx)...])
            guard let port = UInt16(portStr), port > 0 else {
                throw SshInstallerError(code: "invalid_target", message: "Invalid SSH port '\(portStr)'.")
            }
            return (host, port)
        }
        return (input, 22)
    }
}

/// Server host key metadata returned by TOFU probing.
public struct SshHostKeyInfo: Codable, Equatable, Sendable {
    public let algorithm: String
    public let fingerprintSha256: String
    public let publicKeyOpenssh: String

    enum CodingKeys: String, CodingKey {
        case algorithm
        case fingerprintSha256 = "fingerprint_sha256"
        case publicKeyOpenssh = "public_key_openssh"
    }
}

/// Newly generated on-device Ed25519 SSH keypair.
public struct SshGeneratedKeyPair: Codable, Equatable, Sendable {
    public let algorithm: String
    public let privateKeyOpenssh: String
    public let publicKeyOpenssh: String
    public let fingerprintSha256: String

    enum CodingKeys: String, CodingKey {
        case algorithm
        case privateKeyOpenssh = "private_key_openssh"
        case publicKeyOpenssh = "public_key_openssh"
        case fingerprintSha256 = "fingerprint_sha256"
    }
}

/// Metadata from validating an imported or pasted private key.
public struct SshInspectedKey: Codable, Equatable, Sendable {
    public let algorithm: String
    public let publicKeyOpenssh: String
    public let fingerprintSha256: String

    enum CodingKeys: String, CodingKey {
        case algorithm
        case publicKeyOpenssh = "public_key_openssh"
        case fingerprintSha256 = "fingerprint_sha256"
    }
}

/// Credentials passed in memory only for an SSH install job.
public enum SshAuthMethod: Encodable, Sendable {
    case privateKey(privateKey: String, passphrase: String?)
    case password(String)

    private enum CodingKeys: String, CodingKey {
        case kind
        case privateKey = "private_key"
        case passphrase
        case password
    }

    public func encode(to encoder: Encoder) throws {
        var container = encoder.container(keyedBy: CodingKeys.self)
        switch self {
        case let .privateKey(key, pass):
            try container.encode("private_key", forKey: .kind)
            try container.encode(key, forKey: .privateKey)
            try container.encodeIfPresent(pass, forKey: .passphrase)
        case let .password(pass):
            try container.encode("password", forKey: .kind)
            try container.encode(pass, forKey: .password)
        }
    }
}

public struct SshPhoneEnrollment: Encodable, Sendable {
    public let name: String
    public let publicKey: String

    public init(name: String, publicKey: String) {
        self.name = name
        self.publicKey = publicKey
    }

    enum CodingKeys: String, CodingKey {
        case name
        case publicKey = "public_key"
    }
}

public struct SshRelayConfigEntry: Encodable, Sendable {
    public let endpoint: String
    public let name: String?
    public let pin: String?

    public init(endpoint: String, name: String? = nil, pin: String? = nil) {
        self.endpoint = endpoint
        self.name = name
        self.pin = pin
    }
}

public struct SshInstallRequest: Encodable, Sendable {
    public let target: SshTarget
    public let auth: SshAuthMethod
    public let expectedHostKey: String
    public let phone: SshPhoneEnrollment
    public let agents: [String]
    public let relays: [SshRelayConfigEntry]
    public let enableRelays: Bool

    public init(
        target: SshTarget,
        auth: SshAuthMethod,
        expectedHostKey: String,
        phone: SshPhoneEnrollment,
        agents: [String],
        relays: [SshRelayConfigEntry],
        enableRelays: Bool
    ) {
        self.target = target
        self.auth = auth
        self.expectedHostKey = expectedHostKey
        self.phone = phone
        self.agents = agents
        self.relays = relays
        self.enableRelays = enableRelays
    }

    enum CodingKeys: String, CodingKey {
        case target, auth, phone, agents, relays
        case expectedHostKey = "expected_host_key"
        case enableRelays = "enable_relays"
    }
}

public enum SshInstallPhase: String, Decodable, Equatable, Sendable {
    case connecting
    case preflight
    case installing
    case enrolling
    case awaitingRelaySignature = "awaiting_relay_signature"
    case done
    case failed
    case cancelled
}

public enum SshStepState: String, Decodable, Equatable, Sendable {
    case pending
    case running
    case done
    case skipped
    case failed
}

public struct SshInstallStep: Decodable, Equatable, Identifiable, Sendable {
    public let id: String
    public let label: String
    public let state: SshStepState
}

public struct SshPreflightInfo: Decodable, Equatable, Sendable {
    public let os: String
    public let arch: String
    public let osPretty: String
    public let hostname: String
    public let user: String
    public let hasCore: Bool
    public let hasDaemon: Bool
    public let hasApp: Bool
    public let existingAgents: [String]

    enum CodingKeys: String, CodingKey {
        case os, arch, hostname, user
        case osPretty = "os_pretty"
        case hasCore = "has_core"
        case hasDaemon = "has_daemon"
        case hasApp = "has_app"
        case existingAgents = "existing_agents"
    }
}

public struct SshEnrolledHost: Decodable, Equatable, Sendable {
    public let device: String
    public let computer: String
    public let fingerprint: String
    public let origins: [String]
}

public struct SshRelayEnrollResult: Decodable, Equatable, Sendable {
    public let identity: String
    public let route: String
    public let relays: [String]
    public let pins: [String: String]?
}

public struct SshInstallSnapshot: Decodable, Equatable, Sendable {
    public let jobID: String
    public let phase: SshInstallPhase
    public let message: String
    public let steps: [SshInstallStep]
    public let preflight: SshPreflightInfo?
    public let logTail: [String]
    public let enrolled: SshEnrolledHost?
    public let relayInfo: SshRelayEnrollResult?
    public let error: String?
    public let errorCode: String?

    enum CodingKeys: String, CodingKey {
        case phase, message, steps, preflight, enrolled, error
        case jobID = "job_id"
        case logTail = "log_tail"
        case relayInfo = "relay_info"
        case errorCode = "error_code"
    }

    public var progress: Double {
        guard !steps.isEmpty else { return 0.1 }
        let done = steps.filter { $0.state == .done || $0.state == .skipped }.count
        let running = steps.filter { $0.state == .running }.count
        return min(1.0, (Double(done) + Double(running) * 0.4) / Double(steps.count))
    }
}

/// Bridge to `crates/sheprd-ssh` via `sheprd-fleet-ffi`.
public enum SshInstallerFFI {
    public static func generateKey(comment: String) throws -> SshGeneratedKeyPair {
        struct Req: Encodable {
            let call = "ssh_generate_key"
            let comment: String
        }
        return try call(Req(comment: comment))
    }

    public static func inspectKey(privateKey: String, passphrase: String? = nil) throws -> SshInspectedKey {
        struct Req: Encodable {
            let call = "ssh_inspect_key"
            let private_key: String
            let passphrase: String?
        }
        return try call(Req(private_key: privateKey, passphrase: passphrase))
    }

    public static func probeHostKey(host: String, port: UInt16 = 22, timeoutMs: UInt64 = 15_000) throws -> SshHostKeyInfo {
        struct Req: Encodable {
            let call = "ssh_probe_host_key"
            let host: String
            let port: UInt16
            let timeout_ms: UInt64
        }
        return try call(Req(host: host, port: port, timeout_ms: timeoutMs))
    }

    public static func startInstall(_ request: SshInstallRequest) throws -> String {
        struct Req: Encodable {
            let call = "ssh_start_install"
            let request: SshInstallRequest
        }
        struct Ans: Decodable { let job_id: String }
        let ans: Ans = try call(Req(request: request))
        return ans.job_id
    }

    public static func pollInstall(jobID: String) throws -> SshInstallSnapshot {
        struct Req: Encodable {
            let call = "ssh_poll_install"
            let job_id: String
        }
        return try call(Req(job_id: jobID))
    }

    public static func submitRelayEnroll(jobID: String, signedRequestJSON: String?) throws {
        struct Req: Encodable {
            let call = "ssh_submit_relay_enroll"
            let job_id: String
            let signed_request: String?
        }
        struct Ans: Decodable { let submitted: Bool }
        let _: Ans = try call(Req(job_id: jobID, signed_request: signedRequestJSON))
    }

    public static func cancelInstall(jobID: String) throws {
        struct Req: Encodable {
            let call = "ssh_cancel_install"
            let job_id: String
        }
        struct Ans: Decodable { let cancelled: Bool }
        let _: Ans = try call(Req(job_id: jobID))
    }

    private struct OkBox<Payload: Decodable>: Decodable {
        let ok: Payload
    }

    private static func call<T: Decodable>(_ request: some Encodable) throws -> T {
        let answer = try FleetLogFFI.invoke(request)
        let envelope = try JSONDecoder().decode(FleetLogFFI.Envelope.self, from: answer)
        if let err = envelope.error {
            throw SshInstallerError(
                code: err.rule ?? err.kind,
                message: err.message ?? "SSH operation failed."
            )
        }
        return try JSONDecoder().decode(OkBox<T>.self, from: answer).ok
    }
}
