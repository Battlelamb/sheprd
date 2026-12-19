import Foundation

/// Limits from control/vault/{sync,lease}.rs. Body limits apply to the
/// actual JSON bytes, including any escaping by the transport.
public enum VaultSyncWire {
    public static let maxPushBytes = 16 * 1024 * 1024
    public static let maxQueryBytes = 64 * 1024
    public static let maxLeaseBytes = 32 * 1024
    public enum Failure: Error { case invalid }

    static func id(_ value: String) -> Bool {
        (1...64).contains(value.utf8.count) && value.utf8.allSatisfy {
            (48...57).contains($0) || (65...90).contains($0) || (97...122).contains($0) || $0 == 45 || $0 == 95
        }
    }

    static func hex(_ value: String) -> Bool {
        value.utf8.count == 64 && value.utf8.allSatisfy {
            (48...57).contains($0) || (65...70).contains($0) || (97...102).contains($0)
        }
    }

    static func check(_ recipient: String, _ senders: [String: UInt64]) throws {
        guard hex(recipient), senders.count <= 48, senders.keys.allSatisfy(hex) else { throw Failure.invalid }
    }
}

public enum SyncKind: String, Codable, Sendable {
    case entry, delivery, snapshot
    case resyncRequest = "resync_request"
}

public struct SyncEnvelope: Codable, Equatable, Sendable, CustomStringConvertible {
    public let id: String
    public let senderMemberID: String
    public let recipientMemberID: String
    public let seq: UInt64
    public let createdSecs: UInt64
    public let kind: SyncKind
    public let ciphertextB64: String
    public var description: String { "SyncEnvelope(\(kind), seq \(seq))" }

    enum CodingKeys: String, CodingKey {
        case id, seq, kind
        case senderMemberID = "sender_member_id"
        case recipientMemberID = "recipient_member_id"
        case createdSecs = "created_secs"
        case ciphertextB64 = "ciphertext_b64"
    }

    public init(id: String, senderMemberID: String, recipientMemberID: String, seq: UInt64,
                createdSecs: UInt64, kind: SyncKind, ciphertextB64: String) {
        self.id = id
        self.senderMemberID = senderMemberID
        self.recipientMemberID = recipientMemberID
        self.seq = seq
        self.createdSecs = createdSecs
        self.kind = kind
        self.ciphertextB64 = ciphertextB64
    }

    @discardableResult public func check() throws -> Int {
        let limit = 1024 * 1024
        guard VaultSyncWire.id(id), VaultSyncWire.hex(senderMemberID), VaultSyncWire.hex(recipientMemberID),
              senderMemberID.lowercased() != recipientMemberID.lowercased(), seq > 0,
              ciphertextB64.utf8.count <= (limit + 2) / 3 * 4,
              let bytes = Data(base64Encoded: ciphertextB64), (1...limit).contains(bytes.count),
              bytes.base64EncodedString() == ciphertextB64 else { throw VaultSyncWire.Failure.invalid }
        return bytes.count
    }
}

public struct SyncPush: Codable, Equatable, Sendable {
    public let envelopes: [SyncEnvelope]
    public init(envelopes: [SyncEnvelope]) { self.envelopes = envelopes }
    public func check() throws {
        guard (1...64).contains(envelopes.count) else { throw VaultSyncWire.Failure.invalid }
        var encoded = 0
        for envelope in envelopes {
            encoded += envelope.ciphertextB64.utf8.count
            guard encoded <= VaultSyncWire.maxPushBytes else { throw VaultSyncWire.Failure.invalid }
            try envelope.check()
        }
    }
}

public struct SyncPushReply: Codable, Equatable, Sendable {
    public let accepted: UInt64
    public let duplicate: UInt64
    public let droppedUnknownRecipient: UInt64
    enum CodingKeys: String, CodingKey {
        case accepted, duplicate
        case droppedUnknownRecipient = "dropped_unknown_recipient"
    }
}

public struct SyncPullQuery: Codable, Equatable, Sendable {
    public let recipient: String
    public let afterSeq: [String: UInt64]
    enum CodingKeys: String, CodingKey { case recipient, afterSeq = "after_seq" }
    public init(recipient: String, afterSeq: [String: UInt64] = [:]) {
        self.recipient = recipient
        self.afterSeq = afterSeq
    }
    public init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        recipient = try c.decode(String.self, forKey: .recipient)
        afterSeq = c.contains(.afterSeq) ? try c.decode([String: UInt64].self, forKey: .afterSeq) : [:]
    }
    public func check() throws { try VaultSyncWire.check(recipient, afterSeq) }
}

public struct SyncPullReply: Codable, Equatable, Sendable {
    public let envelopes: [SyncEnvelope]
    public let resyncRequired: Bool
    public let more: Bool
    enum CodingKeys: String, CodingKey { case envelopes, resyncRequired = "resync_required", more }
    public init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        resyncRequired = try c.decode(Bool.self, forKey: .resyncRequired)
        more = c.contains(.more) ? try c.decode(Bool.self, forKey: .more) : false
        envelopes = try c.decode([SyncEnvelope].self, forKey: .envelopes)
        guard envelopes.count <= 64 else { throw VaultSyncWire.Failure.invalid }
        var total = 0
        for envelope in envelopes { total += try envelope.check() }
        guard total <= 8 * 1024 * 1024 else { throw VaultSyncWire.Failure.invalid }
    }
}

public struct SyncAck: Codable, Equatable, Sendable {
    public let recipient: String
    public let throughSeq: [String: UInt64]
    enum CodingKeys: String, CodingKey { case recipient, throughSeq = "through_seq" }
    public init(recipient: String, throughSeq: [String: UInt64]) {
        self.recipient = recipient
        self.throughSeq = throughSeq
    }
    public func check() throws { try VaultSyncWire.check(recipient, throughSeq) }
}

public struct SyncAckReply: Codable, Equatable, Sendable {
    public let freed: UInt64
}

public struct LeaseRequest: Codable, Equatable, Sendable {
    public let entryID: String
    public let rejectedTokenID: String?
    /// Optional fleet requester from the daemon's flattened LeaseQuery.
    public let member: String?
    enum CodingKeys: String, CodingKey { case entryID = "entry_id", rejectedTokenID = "rejected_token_id", member }
    public init(entryID: String, rejectedTokenID: String? = nil, member: String? = nil) {
        self.entryID = entryID
        self.rejectedTokenID = rejectedTokenID
        self.member = member
    }
    public func check() throws {
        guard VaultSyncWire.id(entryID), rejectedTokenID.map(VaultSyncWire.hex) ?? true,
              member.map(VaultSyncWire.hex) ?? true else {
            throw VaultSyncWire.Failure.invalid
        }
    }
}

public struct LeaseGrant: Codable, Equatable, Sendable, CustomStringConvertible, CustomDebugStringConvertible {
    public let accessToken: VaultSecret
    public let expiresAtSecs: UInt64
    public let tokenID: String
    public var description: String { "LeaseGrant(redacted)" }
    public var debugDescription: String { description }
    enum CodingKeys: String, CodingKey {
        case accessToken = "access_token", expiresAtSecs = "expires_at_secs", tokenID = "token_id"
    }

    public init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        accessToken = VaultSecret(try c.decode(String.self, forKey: .accessToken))
        expiresAtSecs = try c.decode(UInt64.self, forKey: .expiresAtSecs)
        tokenID = try c.decode(String.self, forKey: .tokenID)
        guard VaultSyncWire.hex(tokenID), (1...16384).contains(accessToken.text.utf8.count) else {
            throw VaultSyncWire.Failure.invalid
        }
    }

    public func encode(to encoder: Encoder) throws {
        var c = encoder.container(keyedBy: CodingKeys.self)
        try c.encode(accessToken.text, forKey: .accessToken)
        try c.encode(expiresAtSecs, forKey: .expiresAtSecs)
        try c.encode(tokenID, forKey: .tokenID)
    }
}
