import Foundation

// The vault's phone API, version 1 (`docs/mobile-secret-vault-plan.md`,
// Delivery > Wire), checked against `Fixtures/vault/wire-v1.json`, which
// the daemon and Android read too. Words the daemon may add later decode
// as `other`, so an older phone still reads a newer computer's answers.

/// A word of the wire, such as a status or a refusal, kept as is when this
/// build does not know it. Each word type states its own `Codable` members,
/// which call these, so no synthesized coding competes with them.
public protocol VaultWord: Codable, Hashable, Sendable {
    init(rawValue: String)
    var rawValue: String { get }
}

extension VaultWord {
    static func decodeWord(_ decoder: Decoder) throws -> Self {
        Self(rawValue: try decoder.singleValueContainer().decode(String.self))
    }

    func encodeWord(_ encoder: Encoder) throws {
        var c = encoder.singleValueContainer()
        try c.encode(rawValue)
    }
}

/// What a delivery writes for: the computer as a whole (its agents'
/// environment), or one workspace's worktree.
public enum VaultTarget: Codable, Equatable, Hashable, Sendable {
    case computer
    case workspace(String)

    enum CodingKeys: String, CodingKey { case kind, workspace }

    public init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        switch try c.decode(String.self, forKey: .kind) {
        case "computer": self = .computer
        case "workspace": self = .workspace(try c.decode(String.self, forKey: .workspace))
        case let kind:
            throw DecodingError.dataCorruptedError(forKey: .kind, in: c, debugDescription: "Unknown target \(kind)")
        }
    }

    public func encode(to encoder: Encoder) throws {
        var c = encoder.container(keyedBy: CodingKeys.self)
        switch self {
        case .computer:
            try c.encode("computer", forKey: .kind)
        case let .workspace(workspace):
            try c.encode("workspace", forKey: .kind)
            try c.encode(workspace, forKey: .workspace)
        }
    }
}

/// Where an agent's request came from.
public enum VaultRequestSource: VaultWord {
    /// A `:::secret` block in a chat.
    case chat
    /// `sheprd modal secret` or `sheprd-remote-control secret request`.
    case command
    case other(String)

    public init(from decoder: Decoder) throws { self = try Self.decodeWord(decoder) }
    public func encode(to encoder: Encoder) throws { try encodeWord(encoder) }

    public init(rawValue: String) {
        switch rawValue {
        case "chat": self = .chat
        case "command": self = .command
        default: self = .other(rawValue)
        }
    }

    public var rawValue: String {
        switch self {
        case .chat: "chat"
        case .command: "command"
        case let .other(word): word
        }
    }
}

/// A pending secret request, as the daemon parsed it: everything here but
/// `title` and `reason` is the daemon's own reading, not the agent's text.
public struct VaultRequest: Codable, Equatable, Hashable, Identifiable, Sendable {
    public var id: String
    public var pane: String
    public var workspace: String?
    /// The computer's name, as it calls itself.
    public var computer: String
    public var worktree: String?
    /// The worktree's normalized remote URL.
    public var repository: String?
    public var key: String
    public var dest: String
    /// The agent's words: show them quoted, as untrusted text.
    public var title: String
    public var reason: String
    public var source: VaultRequestSource
    /// Unix seconds.
    public var created: Int64

    public init(
        id: String, pane: String, workspace: String? = nil, computer: String, worktree: String? = nil,
        repository: String? = nil, key: String, dest: String, title: String = "", reason: String = "",
        source: VaultRequestSource = .chat, created: Int64 = 0
    ) {
        self.id = id
        self.pane = pane
        self.workspace = workspace
        self.computer = computer
        self.worktree = worktree
        self.repository = repository
        self.key = key
        self.dest = dest
        self.title = title
        self.reason = reason
        self.source = source
        self.created = created
    }

    enum CodingKeys: String, CodingKey {
        case id, pane, workspace, computer, worktree, repository, key, dest, title, reason, source, created
    }

    public init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        id = try c.decode(String.self, forKey: .id)
        pane = try c.decode(String.self, forKey: .pane)
        workspace = try c.decodeIfPresent(String.self, forKey: .workspace)
        computer = try c.decode(String.self, forKey: .computer)
        worktree = try c.decodeIfPresent(String.self, forKey: .worktree)
        repository = try c.decodeIfPresent(String.self, forKey: .repository)
        key = try c.decode(String.self, forKey: .key)
        dest = try c.decode(String.self, forKey: .dest)
        title = try c.decodeIfPresent(String.self, forKey: .title) ?? ""
        reason = try c.decodeIfPresent(String.self, forKey: .reason) ?? ""
        source = try c.decodeIfPresent(VaultRequestSource.self, forKey: .source) ?? .chat
        created = try c.decodeIfPresent(Int64.self, forKey: .created) ?? 0
    }

    /// Where an answer writes: the request's workspace, or the computer
    /// when it names none.
    public var target: VaultTarget { workspace.map(VaultTarget.workspace) ?? .computer }

    /// The request a chat's `:::secret` card stands for: the newest pending
    /// one on `pane` for `key` and `dest`. A card with no destination
    /// matches on pane and key alone. A command's request has a card of its
    /// own, which names it by `id`.
    public static func pending(in requests: [VaultRequest], pane: String, key: String, dest: String, id: String? = nil) -> VaultRequest? {
        if let id { return requests.first { $0.id == id } }
        let key = key.trimmingCharacters(in: .whitespacesAndNewlines)
        let dest = dest.trimmingCharacters(in: .whitespacesAndNewlines)
        return requests
            .filter { $0.source != .command && $0.pane == pane && $0.key == key && (dest.isEmpty || $0.dest == dest) }
            .max { $0.created < $1.created }
    }
}

/// `GET /api/v2/vault/requests`.
public struct VaultRequestsResponse: Codable, Equatable, Sendable {
    public var requests: [VaultRequest]

    public init(requests: [VaultRequest]) { self.requests = requests }
}

/// One value to write. Its value prints redacted, like `VaultSecret`.
public struct VaultDeliverItem: Codable, Equatable, Sendable {
    public var name: String
    public var value: VaultSecret
    public var target: VaultTarget
    public var dest: String
    /// The pending request this answers, if any.
    public var request: String?
    /// Writes even where git would track the file (`not_ignored`).
    public var allowTracked: Bool
    /// Replace only the copy at this generation, checked at write time.
    public let expectedGeneration: Int64?

    public init(
        name: String, value: VaultSecret, target: VaultTarget, dest: String,
        request: String? = nil, allowTracked: Bool = false, expectedGeneration: Int64? = nil
    ) {
        self.name = name
        self.value = value
        self.target = target
        self.dest = dest
        self.request = request
        self.allowTracked = allowTracked
        self.expectedGeneration = expectedGeneration
    }

    /// The answer to `request`, sent with the daemon's own key, target,
    /// and destination.
    public init(answering request: VaultRequest, value: VaultSecret, allowTracked: Bool = false) {
        self.init(
            name: request.key, value: value, target: request.target, dest: request.dest,
            request: request.id, allowTracked: allowTracked
        )
    }

    enum CodingKeys: String, CodingKey {
        case name, value, target, dest, request
        case allowTracked = "allow_tracked"
        case expectedGeneration = "expected_generation"
    }

    public init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        name = try c.decode(String.self, forKey: .name)
        value = VaultSecret(try c.decode(String.self, forKey: .value))
        target = try c.decode(VaultTarget.self, forKey: .target)
        dest = try c.decode(String.self, forKey: .dest)
        request = try c.decodeIfPresent(String.self, forKey: .request)
        allowTracked = try c.decodeIfPresent(Bool.self, forKey: .allowTracked) ?? false
        expectedGeneration = try c.decodeIfPresent(Int64.self, forKey: .expectedGeneration)
    }

    public func encode(to encoder: Encoder) throws {
        var c = encoder.container(keyedBy: CodingKeys.self)
        try c.encode(name, forKey: .name)
        try c.encode(value.text, forKey: .value)
        try c.encode(target, forKey: .target)
        try c.encode(dest, forKey: .dest)
        try c.encodeIfPresent(request, forKey: .request)
        if allowTracked { try c.encode(true, forKey: .allowTracked) }
        try c.encodeIfPresent(expectedGeneration, forKey: .expectedGeneration)
    }
}

/// `POST /api/v2/vault/deliver`: at most `maxItems` items, one receipt each.
public struct VaultDeliverRequest: Codable, Equatable, Sendable {
    public static let maxItems = 16
    public var items: [VaultDeliverItem]

    public init(items: [VaultDeliverItem]) { self.items = items }
}

public enum VaultDeliverStatus: VaultWord {
    case written
    case refused
    case other(String)

    public init(from decoder: Decoder) throws { self = try Self.decodeWord(decoder) }
    public func encode(to encoder: Encoder) throws { try encodeWord(encoder) }

    public init(rawValue: String) {
        switch rawValue {
        case "written": self = .written
        case "refused": self = .refused
        default: self = .other(rawValue)
        }
    }

    public var rawValue: String {
        switch self {
        case .written: "written"
        case .refused: "refused"
        case let .other(word): word
        }
    }
}

/// Why a computer refused to write a value.
public enum VaultRefusal: VaultWord {
    case unknownRequest
    case requestMismatch
    case invalidName
    case invalidDestination
    case tooLarge
    case noWorkspace
    case outsideRoot
    /// Git would track the file; resending with `allowTracked` writes it.
    case notIgnored
    case superseded
    case writeFailed
    case other(String)

    public init(from decoder: Decoder) throws { self = try Self.decodeWord(decoder) }
    public func encode(to encoder: Encoder) throws { try encodeWord(encoder) }

    public init(rawValue: String) {
        switch rawValue {
        case "unknown_request": self = .unknownRequest
        case "request_mismatch": self = .requestMismatch
        case "invalid_name": self = .invalidName
        case "invalid_destination": self = .invalidDestination
        case "too_large": self = .tooLarge
        case "no_workspace": self = .noWorkspace
        case "outside_root": self = .outsideRoot
        case "not_ignored": self = .notIgnored
        case "superseded": self = .superseded
        case "write_failed": self = .writeFailed
        default: self = .other(rawValue)
        }
    }

    public var rawValue: String {
        switch self {
        case .unknownRequest: "unknown_request"
        case .requestMismatch: "request_mismatch"
        case .invalidName: "invalid_name"
        case .invalidDestination: "invalid_destination"
        case .tooLarge: "too_large"
        case .noWorkspace: "no_workspace"
        case .outsideRoot: "outside_root"
        case .notIgnored: "not_ignored"
        case .superseded: "superseded"
        case .writeFailed: "write_failed"
        case let .other(word): word
        }
    }
}

/// What a computer did with one item. Never holds the value.
public struct VaultDeliverReceipt: Codable, Equatable, Sendable {
    public var name: String
    public var status: VaultDeliverStatus
    /// Numbers each write to a place; only grows.
    public var generation: Int64?
    /// The daemon's words, such as "Injected KEY (17 bytes) into .env.local".
    public var summary: String?
    public var reason: VaultRefusal?

    public init(
        name: String, status: VaultDeliverStatus, generation: Int64? = nil,
        summary: String? = nil, reason: VaultRefusal? = nil
    ) {
        self.name = name
        self.status = status
        self.generation = generation
        self.summary = summary
        self.reason = reason
    }
}

public struct VaultDeliverResponse: Codable, Equatable, Sendable {
    public var receipts: [VaultDeliverReceipt]

    public init(receipts: [VaultDeliverReceipt]) { self.receipts = receipts }
}

/// Deletes what one delivery wrote, while its generation is still the
/// latest at that place.
public struct VaultRemoveItem: Codable, Equatable, Sendable {
    public var name: String
    public var target: VaultTarget
    public var dest: String
    public var generation: Int64

    public init(name: String, target: VaultTarget, dest: String, generation: Int64) {
        self.name = name
        self.target = target
        self.dest = dest
        self.generation = generation
    }
}

/// `POST /api/v2/vault/remove`.
public struct VaultRemoveRequest: Codable, Equatable, Sendable {
    public var items: [VaultRemoveItem]

    public init(items: [VaultRemoveItem]) { self.items = items }
}

public enum VaultRemoveStatus: VaultWord {
    case removed
    /// A newer delivery replaced it; that one stays.
    case superseded
    case absent
    case other(String)

    public init(from decoder: Decoder) throws { self = try Self.decodeWord(decoder) }
    public func encode(to encoder: Encoder) throws { try encodeWord(encoder) }

    public init(rawValue: String) {
        switch rawValue {
        case "removed": self = .removed
        case "superseded": self = .superseded
        case "absent": self = .absent
        default: self = .other(rawValue)
        }
    }

    public var rawValue: String {
        switch self {
        case .removed: "removed"
        case .superseded: "superseded"
        case .absent: "absent"
        case let .other(word): word
        }
    }
}

public struct VaultRemoveReceipt: Codable, Equatable, Sendable {
    public var name: String
    public var status: VaultRemoveStatus

    public init(name: String, status: VaultRemoveStatus) {
        self.name = name
        self.status = status
    }
}

public struct VaultRemoveResponse: Codable, Equatable, Sendable {
    public var receipts: [VaultRemoveReceipt]

    public init(receipts: [VaultRemoveReceipt]) { self.receipts = receipts }
}

/// One value a computer holds from this phone.
public struct VaultHeld: Codable, Equatable, Sendable {
    public var name: String
    public var target: VaultTarget
    public var worktree: String?
    public var dest: String
    public var generation: Int64
    /// Unix seconds.
    public var written: Int64

    public init(name: String, target: VaultTarget, worktree: String? = nil, dest: String, generation: Int64, written: Int64) {
        self.name = name
        self.target = target
        self.worktree = worktree
        self.dest = dest
        self.generation = generation
        self.written = written
    }
}

/// `GET /api/v2/vault/held`.
public struct VaultHeldResponse: Codable, Equatable, Sendable {
    public var held: [VaultHeld]

    public init(held: [VaultHeld]) { self.held = held }
}
