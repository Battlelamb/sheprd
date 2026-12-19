import Foundation
import Testing
@testable import SheprdRemoteCore

/// The vault's phone API (`Fixtures/vault/wire-v1.json`), which the daemon
/// and Android check against the same bodies.
struct VaultWireTests {
    static func fixture() throws -> [String: Any] {
        let url = try #require(Bundle.module.url(forResource: "Fixtures/vault/wire-v1", withExtension: "json"))
        return try #require(try JSONSerialization.jsonObject(with: Data(contentsOf: url)) as? [String: Any])
    }

    /// One example body, as the bytes a computer or the phone sends.
    static func body(_ name: String) throws -> Data {
        let section = try #require(try fixture()[name])
        return try JSONSerialization.data(withJSONObject: section)
    }

    static func decode<T: Decodable>(_ type: T.Type, _ name: String) throws -> T {
        try JSONDecoder().decode(type, from: body(name))
    }

    /// Encodes `value` and checks it is the fixture's body, as JSON values
    /// rather than bytes, so key order and spacing do not count.
    static func expectEncodes(_ value: some Encodable, as name: String) throws {
        let encoded = try JSONSerialization.jsonObject(with: JSONEncoder().encode(value)) as? NSDictionary
        let expected = try JSONSerialization.jsonObject(with: body(name)) as? NSDictionary
        #expect(encoded != nil)
        #expect(encoded == expected)
    }

    @Test func decodesRequests() throws {
        let requests = try Self.decode(VaultRequestsResponse.self, "requests_response").requests
        #expect(requests.count == 2)
        let first = try #require(requests.first)
        #expect(first.id == "rq-7d1c9e2a4b6f0835")
        #expect(first.pane == "p-12")
        #expect(first.workspace == "w3")
        #expect(first.computer == "Studio")
        #expect(first.worktree == "/home/user/code/app")
        #expect(first.repository == "https://github.com/org/app")
        #expect(first.key == "STRIPE_TEST_KEY")
        #expect(first.dest == "env-file:.env.test.local")
        #expect(first.title == "Provide STRIPE_TEST_KEY")
        #expect(first.reason == "Run webhook tests")
        #expect(first.source == .chat)
        #expect(first.created == 1_765_200_000)
        #expect(first.target == .workspace("w3"))
        let second = requests[1]
        #expect(second.workspace == nil && second.worktree == nil && second.repository == nil)
        #expect(second.source == .command)
        #expect(second.reason.isEmpty)
        #expect(second.target == .computer)
    }

    @Test func decodesAndEncodesTheDeliverRequest() throws {
        let request = try Self.decode(VaultDeliverRequest.self, "deliver_request")
        #expect(request.items.count == 3)
        #expect(request.items[0].request == "rq-7d1c9e2a4b6f0835")
        #expect(request.items[0].value.text == "not-a-real-secret")
        #expect(request.items[1].allowTracked)
        #expect(request.items[1].value.text.contains("\n"))
        #expect(request.items[2].target == .computer)
        #expect(!request.items[2].allowTracked)
        try Self.expectEncodes(request, as: "deliver_request")
    }

    @Test func answeringARequestUsesItsKeyTargetAndDestination() throws {
        let request = try #require(try Self.decode(VaultRequestsResponse.self, "requests_response").requests.first)
        let item = VaultDeliverItem(answering: request, value: VaultSecret("not-a-real-secret"))
        let fixture = try Self.decode(VaultDeliverRequest.self, "deliver_request")
        #expect(item == fixture.items[0])
    }

    @Test func onlyUpdatesSendThePreviousGeneration() throws {
        let value = VaultSecret("example")
        let first = VaultDeliverItem(name: "K", value: value, target: .computer, dest: "env")
        let update = VaultDeliverItem(name: "K", value: value, target: .computer, dest: "env",
                                      expectedGeneration: 4_294_967_297)
        let request = VaultDeliverRequest(items: [first, update])
        let data = try JSONEncoder().encode(request)
        let json = try #require(try JSONSerialization.jsonObject(with: data) as? [String: [[String: Any]]])
        let items = try #require(json["items"])
        #expect(items[0]["expected_generation"] == nil)
        #expect(items[1]["expected_generation"] as? Int64 == update.expectedGeneration)
        #expect(try JSONDecoder().decode(VaultDeliverRequest.self, from: data) == request)
    }

    @Test func supersededDeliveryIsRefused() throws {
        let data = Data(#"{"name":"K","status":"refused","reason":"superseded"}"#.utf8)
        let receipt = try JSONDecoder().decode(VaultDeliverReceipt.self, from: data)
        #expect(receipt.reason == .superseded)
        #expect(receipt.reason?.rawValue == "superseded")
        var answer = VaultAnswer()
        answer.finish(receipt, dest: "env")
        #expect(answer.step == .refused(.superseded, dest: "env"))
        #expect(VaultRefusal.superseded.words(dest: "file:.env").contains(".env"))
    }

    @Test func decodesDeliverReceipts() throws {
        let receipts = try Self.decode(VaultDeliverResponse.self, "deliver_response").receipts
        #expect(receipts.map(\.status) == [.written, .refused, .written])
        #expect(receipts[0].generation == 4)
        #expect(receipts[0].summary?.contains("STRIPE_TEST_KEY") == true)
        #expect(receipts[1].reason == .outsideRoot)
        #expect(receipts[1].generation == nil)
        #expect(receipts[2].generation == 1)
    }

    @Test func decodesAndEncodesTheRemoveRequest() throws {
        let request = try Self.decode(VaultRemoveRequest.self, "remove_request")
        #expect(request.items.map(\.generation) == [4, 1])
        #expect(request.items[0].target == .workspace("w3"))
        try Self.expectEncodes(request, as: "remove_request")
    }

    @Test func decodesRemoveReceiptsAndHeld() throws {
        let receipts = try Self.decode(VaultRemoveResponse.self, "remove_response").receipts
        #expect(receipts.map(\.status) == [.removed, .superseded])
        let held = try Self.decode(VaultHeldResponse.self, "held_response").held
        #expect(held.count == 2)
        #expect(held[0].worktree == "/home/user/code/app")
        #expect(held[0].written == 1_765_200_200)
        #expect(held[1].target == .computer)
        #expect(held[1].worktree == nil)
    }

    @Test func knowsEveryWordOfTheFixture() throws {
        let enums = try #require(try Self.fixture()["enums"] as? [String: [String]])
        for word in try #require(enums["source"]) {
            #expect(VaultRequestSource(rawValue: word) != .other(word))
            #expect(VaultRequestSource(rawValue: word).rawValue == word)
        }
        for word in try #require(enums["deliver_status"]) {
            #expect(VaultDeliverStatus(rawValue: word) != .other(word))
        }
        for word in try #require(enums["refusal"]) {
            #expect(VaultRefusal(rawValue: word) != .other(word))
            #expect(VaultRefusal(rawValue: word).rawValue == word)
        }
        for word in try #require(enums["remove_status"]) {
            #expect(VaultRemoveStatus(rawValue: word) != .other(word))
        }
    }

    @Test func keepsWordsItDoesNotKnow() throws {
        let data = Data(#"{"name":"K","status":"queued","reason":"rate_limited"}"#.utf8)
        let receipt = try JSONDecoder().decode(VaultDeliverReceipt.self, from: data)
        #expect(receipt.status == .other("queued"))
        #expect(receipt.reason == .other("rate_limited"))
    }

    @Test func refusesAnUnknownTarget() {
        let data = Data(#"{"kind":"galaxy"}"#.utf8)
        #expect(throws: DecodingError.self) { try JSONDecoder().decode(VaultTarget.self, from: data) }
    }

    @Test func aDeliveryNeverPrintsItsValue() {
        let item = VaultDeliverItem(name: "K", value: VaultSecret("not-a-real-secret"), target: .computer, dest: "env")
        #expect(!String(describing: item).contains("not-a-real-secret"))
        #expect(!String(reflecting: item).contains("not-a-real-secret"))
    }
}

extension VaultWireTests {
    @Test func syncAndLeaseRoundTripRustVectors() throws {
        let url = try #require(Bundle.module.url(forResource: "Fixtures/vault/sync-v1", withExtension: "json"))
        let examples = try #require(try JSONSerialization.jsonObject(with: Data(contentsOf: url)) as? [String: Any])
        func roundTrip<T: Codable>(_ type: T.Type, _ name: String) throws -> T {
            let example = try #require(examples[name] as? NSDictionary)
            let decoded = try JSONDecoder().decode(type, from: JSONSerialization.data(withJSONObject: example))
            let encoded = try JSONSerialization.jsonObject(with: JSONEncoder().encode(decoded)) as? NSDictionary
            #expect(encoded == example)
            return decoded
        }
        let push = try roundTrip(SyncPush.self, "sync_push")
        try push.check()
        #expect(push.envelopes.map(\.kind) == [.entry, .delivery, .snapshot, .resyncRequest])
        _ = try roundTrip(SyncPushReply.self, "sync_push_reply")
        try roundTrip(SyncPullQuery.self, "sync_pull_query").check()
        _ = try roundTrip(SyncPullReply.self, "sync_pull_reply")
        try roundTrip(SyncAck.self, "sync_ack").check()
        _ = try roundTrip(SyncAckReply.self, "sync_ack_reply")
        try roundTrip(LeaseRequest.self, "lease_request").check()
        let grant = try roundTrip(LeaseGrant.self, "lease_grant")
        #expect(!String(reflecting: grant).contains(grant.accessToken.text))
    }

    @Test func syncBoundsAndDefaults() throws {
        let sender = String(repeating: "a", count: 64)
        let recipient = String(repeating: "b", count: 64)
        let item = SyncEnvelope(id: "e_1", senderMemberID: sender, recipientMemberID: recipient,
                                seq: .max, createdSecs: 0, kind: .entry, ciphertextB64: "AQ==")
        try SyncPush(envelopes: Array(repeating: item, count: 64)).check()
        #expect(throws: VaultSyncWire.Failure.self) { try SyncPush(envelopes: Array(repeating: item, count: 65)).check() }
        #expect(throws: VaultSyncWire.Failure.self) { try LeaseRequest(entryID: "../x").check() }
        #expect(throws: VaultSyncWire.Failure.self) { try LeaseRequest(entryID: "key", rejectedTokenID: "bad").check() }
        let bad = SyncEnvelope(id: "x", senderMemberID: sender, recipientMemberID: recipient,
                               seq: 1, createdSecs: 0, kind: .entry, ciphertextB64: "AR==")
        #expect(throws: VaultSyncWire.Failure.self) { try bad.check() }
        let reply = try JSONDecoder().decode(SyncPullReply.self, from: Data(#"{"envelopes":[],"resync_required":false}"#.utf8))
        #expect(!reply.more)
    }

    @Test func legacyEntriesAndComputerScope() throws {
        let json = #"{"version":1,"entries":[{"id":"e","name":"TOKEN","created":1,"updated":2,"sealed":"opaque"}]}"#
        let file = try VaultFile(json: Data(json.utf8))
        var entry = try #require(file.entry("e"))
        #expect(entry.origin == .user && entry.sync == .replicate && entry.deliveries.isEmpty)
        #expect(!entry.deployable)
        entry.scope.anyComputer = true
        #expect(entry.deployable)
        entry.scope.repositories = ["org/app"]
        #expect(!entry.deployable)
        entry.scope.repositories = []
        entry.sync = .brokeredLease(refreshOwner: "studio")
        #expect(!entry.deployable)
        entry.origin = .sheprd(feature: "cloud", account: "demo")
        entry.deliveries = [VaultDelivery(entryID: "e", computer: "vm", generation: 4, name: "TOKEN", fingerprint: "pin")]
        let encoded = try JSONEncoder().encode(entry)
        let text = String(decoding: encoded, as: UTF8.self)
        #expect(text.contains(#""kind":"brokered_lease""#))
        #expect(text.contains(#""refresh_owner":"studio""#))
        #expect(try JSONDecoder().decode(VaultEntry.self, from: encoded) == entry)
    }

    @Test func deliveryGenerationsArePerComputer() throws {
        var entry = VaultEntry(id: "e", name: "TOKEN", created: 1, updated: 2, sealed: "opaque")
        let first = VaultDelivery(entryID: "e", computer: "vm", generation: 1, name: "TOKEN", fingerprint: "pin")
        try entry.record(first)
        try entry.record(VaultDelivery(entryID: "e", computer: "other", generation: 1, name: "TOKEN", fingerprint: "pin2"))
        var next = first
        next.generation = 2
        try entry.record(next)
        #expect(throws: VaultSyncWire.Failure.self) { try entry.record(first) }
        let latest = next
        next.state = .removed
        try entry.record(next)
        #expect(throws: VaultSyncWire.Failure.self) { try entry.record(latest) }
        #expect(entry.deliveries.map(\.state) == [.removed, .written])
    }

    @Test func cloudInitNeverIncludesVaultData() throws {
        let entry = VaultEntry(id: "vault-canary-id", name: "VAULT_CANARY_KEY", scope: VaultScope(anyComputer: true),
                               created: 1, updated: 1, sealed: "vault-canary-sealed")
        #expect(entry.deployable)
        let rendered = try ServerCloudInit.render(.init(
            serverName: "sheprd-nyc3-1234", bootstrapSecret: "sec_xyz",
            phone: .init(deviceID: "dev-phone-1", name: "iPhone", publicKey: "PublicKeyB64", dial: "DialPub", tunnel: "TunnelPub"),
            agents: [.claude]
        ))
        let files = rendered.components(separatedBy: .newlines).compactMap { line -> String? in
            let field = line.trimmingCharacters(in: .whitespaces)
            guard field.hasPrefix("content: "), let data = Data(base64Encoded: String(field.dropFirst(9))) else { return nil }
            return String(decoding: data, as: UTF8.self)
        }
        #expect(!files.isEmpty)
        for part in files + [rendered] {
            for marker in [entry.name, entry.id, entry.sealed, "/api/v2/vault/", "vault.deploy"] {
                #expect(!part.contains(marker))
            }
        }
    }
}
