import Foundation

public enum SyncMode: Codable, Equatable, Sendable {
    case replicate, brokeredLease(refreshOwner: String), localOnly
    enum Keys: String, CodingKey { case kind, refreshOwner = "refresh_owner" }

    public init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: Keys.self)
        switch try c.decode(String.self, forKey: .kind) {
        case "replicate": self = .replicate
        case "local_only": self = .localOnly
        case "brokered_lease": self = .brokeredLease(refreshOwner: try c.decode(String.self, forKey: .refreshOwner))
        default: throw VaultSyncWire.Failure.invalid
        }
    }

    public func encode(to encoder: Encoder) throws {
        var c = encoder.container(keyedBy: Keys.self)
        switch self {
        case .replicate: try c.encode("replicate", forKey: .kind)
        case .localOnly: try c.encode("local_only", forKey: .kind)
        case let .brokeredLease(owner):
            try c.encode("brokered_lease", forKey: .kind)
            try c.encode(owner, forKey: .refreshOwner)
        }
    }
}

public enum CredentialOrigin: Codable, Equatable, Sendable {
    case user, sheprd(feature: String, account: String)
    enum Keys: String, CodingKey { case kind, feature, account }

    public init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: Keys.self)
        switch try c.decode(String.self, forKey: .kind) {
        case "user": self = .user
        case "sheprd":
            self = .sheprd(feature: try c.decode(String.self, forKey: .feature),
                           account: try c.decode(String.self, forKey: .account))
        default: throw VaultSyncWire.Failure.invalid
        }
    }

    public func encode(to encoder: Encoder) throws {
        var c = encoder.container(keyedBy: Keys.self)
        switch self {
        case .user: try c.encode("user", forKey: .kind)
        case let .sheprd(feature, account):
            try c.encode("sheprd", forKey: .kind)
            try c.encode(feature, forKey: .feature)
            try c.encode(account, forKey: .account)
        }
    }
}

/// A persisted delivery target uses Rust's externally tagged representation.
/// The daemon API separately uses VaultTarget with a "kind" discriminator.
public struct VaultDelivery: Codable, Equatable, Sendable {
    public enum State: String, Codable, Sendable { case written, removed }
    public enum Target: Codable, Equatable, Sendable {
        case computer, workspace(String)
        public init(from decoder: Decoder) throws {
            let c = try decoder.singleValueContainer()
            if (try? c.decode(String.self)) == "computer" { self = .computer }
            else if let path = try c.decode([String: String].self)["workspace"] { self = .workspace(path) }
            else { throw VaultSyncWire.Failure.invalid }
        }

        public func encode(to encoder: Encoder) throws {
            var c = encoder.singleValueContainer()
            switch self {
            case .computer: try c.encode("computer")
            case let .workspace(path): try c.encode(["workspace": path])
            }
        }
    }

    public let entryID: String
    public let computer: String
    public let target: Target
    public let dest: String
    public var generation: Int64
    public var state: State
    public var at: UInt64
    public var receipt: String?
    // Local metadata keeps the original remote key through a rename.
    public var name: String?
    public var fingerprint: String?

    enum CodingKeys: String, CodingKey {
        case entryID = "entry_id", computer, target, dest, generation, state, at, receipt, name, fingerprint
    }

    public init(entryID: String, computer: String, generation: Int64, name: String, fingerprint: String) {
        self.entryID = entryID
        self.computer = computer
        self.generation = generation
        self.name = name
        self.fingerprint = fingerprint
        target = .computer
        dest = "env"
        state = .written
        at = UInt64(Date().timeIntervalSince1970)
    }
}

extension VaultEntry {
    /// Receipt generations are per location. A delayed receipt cannot
    /// replace a newer write or resurrect a removed copy.
    public mutating func record(_ delivery: VaultDelivery) throws {
        guard delivery.entryID == id, delivery.generation > 0 else { throw VaultSyncWire.Failure.invalid }
        if let index = deliveries.firstIndex(where: {
            $0.computer == delivery.computer && $0.target == delivery.target && $0.dest == delivery.dest
        }) {
            let old = deliveries[index]
            guard delivery.generation > old.generation ||
                    (delivery.generation == old.generation && delivery.state == .removed)
            else { throw VaultSyncWire.Failure.invalid }
            deliveries[index] = delivery
        } else {
            deliveries.append(delivery)
        }
    }

    public var canSend: Bool { sync == .replicate && origin == .user }
    public var deployable: Bool { canSend && scope.anyComputer && scope.repositories.isEmpty }
    public func allowsComputer(_ device: String) -> Bool {
        canSend && scope.repositories.isEmpty && (scope.anyComputer || scope.computers.contains(device))
    }
}
