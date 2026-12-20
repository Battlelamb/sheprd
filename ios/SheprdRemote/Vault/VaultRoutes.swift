import Foundation
import SheprdRemoteCore

extension RemoteClient {
    func vaultSync(_ body: SyncPush, bearer: String) async throws -> SyncPushReply {
        try body.check()
        return try await send("POST", "/api/v2/vault/sync", body: body, bearer: bearer)
    }

    func vaultSyncPull(_ body: SyncPullQuery, bearer: String) async throws -> SyncPullReply {
        try body.check()
        let reply: SyncPullReply = try await send("POST", "/api/v2/vault/sync/pull", body: body, bearer: bearer)
        guard reply.envelopes.allSatisfy({ $0.recipientMemberID.lowercased() == body.recipient.lowercased() })
        else { throw VaultSyncWire.Failure.invalid }
        return reply
    }

    func vaultSyncAck(_ body: SyncAck, bearer: String) async throws -> SyncAckReply {
        try body.check()
        return try await send("POST", "/api/v2/vault/sync/ack", body: body, bearer: bearer)
    }

    func vaultLease(_ body: LeaseRequest, bearer: String) async throws -> LeaseGrant {
        try body.check()
        return try await send("POST", "/api/v2/vault/lease", body: body, bearer: bearer)
    }
}
