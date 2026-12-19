import CryptoKit
import SheprdRemoteCore
import Synchronization
import XCTest
@testable import SheprdRemote

/// Real sealed files, isolated from Application Support and the device Keychain.
@MainActor
final class OutboxRecoveryTests: XCTestCase {
    private final class Fixture: Sendable {
        let folder = URL.temporaryDirectory.appending(path: UUID().uuidString, directoryHint: .isDirectory)
        let key = Mutex<Data?>(nil)
        let locked = Mutex(false)
        var file: URL { folder.appending(path: "messages") }

        var disk: OutboxDisk {
            OutboxDisk(directory: folder, readKey: { [self] in
                if locked.withLock({ $0 }) { throw CocoaError(.fileReadNoPermission) }
                return key.withLock { $0 }
            }, writeKey: { [self] value in key.withLock { $0 = value } })
        }
    }

    private func fixture() throws -> Fixture {
        let fixture = Fixture()
        let folder = fixture.folder
        try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
        addTeardownBlock { try FileManager.default.removeItem(at: folder) }
        return fixture
    }

    private func prompt(uncertain: Bool = true) throws -> PhonePrompt {
        let cursor = Cursor(epoch: UUID(), seq: 3)
        return PhonePrompt(key: PaneKey(device: "test", pane: "chat"),
                           fingerprint: try XCTUnwrap(Fingerprint(String(repeating: "ab", count: 32))),
                           cursor: cursor, target: .init(Transcript(agent: "Agent"), cursor),
                           text: "Never replay this", pictures: [Data([1, 2])], uncertain: uncertain)
    }

    func testReviewDispatchRequiresTheOriginalLiveChatAndAnEmptyOutbox() async throws {
        let f = try fixture()
        let box = PhoneOutbox(disk: f.disk)
        await box.load()
        let pending = try prompt()
        let pane = pending.key
        let original = Cursor(epoch: UUID(), seq: 3)
        let store = ChatStore(key: pane, cached: .init(cursor: original, transcript: Transcript(agent: "Agent")))
        let observer = ChatScreenObserver(key: pane, fallbackTitle: "Chat")
        @MainActor func review() -> ReviewSession {
            ReviewSession(store: store, draft: TurnReviewDraft(), observer: observer, workspace: "w", selected: 1)
        }
        XCTAssertThrowsError(try review().dispatchEpoch(outbox: box, pin: pending.fingerprint))
        store.apply(.chatResumed(pane: pane.pane, cursor: original, connected: true))
        let session = review()
        XCTAssertEqual(try session.dispatchEpoch(outbox: box, pin: pending.fingerprint),
                       original.epoch.uuidString.lowercased())
        store.markStale()
        XCTAssertThrowsError(try session.dispatchEpoch(outbox: box, pin: pending.fingerprint))
        // A resume only confirms a cached cursor. A replacement chat needs its own snapshot.
        let replacement = Cursor(epoch: UUID(), seq: 1)
        store.apply(.chatResumed(pane: pane.pane, cursor: replacement, connected: true))
        XCTAssertThrowsError(try review().dispatchEpoch(outbox: box, pin: pending.fingerprint))
        let json = """
        {"pane":"\(pane.pane)","connected":true,"transcript":{"agent":"Agent"},
         "cursor":{"epoch":"\(replacement.epoch)","seq":\(replacement.seq)}}
        """
        store.apply(.chatSnapshot(try JSONDecoder().decode(ChatSnapshot.self, from: Data(json.utf8))))
        XCTAssertThrowsError(try session.dispatchEpoch(outbox: box, pin: pending.fingerprint))
        let next = review()
        XCTAssertEqual(try next.dispatchEpoch(outbox: box, pin: pending.fingerprint),
                       replacement.epoch.uuidString.lowercased())
        let saved = await box.enqueue(pending)
        XCTAssertTrue(saved)
        XCTAssertThrowsError(try next.dispatchEpoch(outbox: box, pin: pending.fingerprint))
    }

    func testPrivatePromptsPinSelectionAndRecheckTheQueue() async throws {
        let f = try fixture()
        let box = PhoneOutbox(disk: f.disk)
        await box.load()
        let pending = try prompt()
        func target(_ epoch: String?) -> PromptDestination {
            PromptDestination(key: pending.key, pin: pending.fingerprint, workspace: "w", epoch: epoch)
        }
        let chosen = target("original")
        XCTAssertEqual(try chosen.checkedEpoch(current: chosen, outbox: box), "original")
        XCTAssertThrowsError(try chosen.checkedEpoch(current: target("replacement"), outbox: box))
        XCTAssertThrowsError(try target(nil).checkedEpoch(current: target(nil), outbox: box))
        let saved = await box.enqueue(pending)
        XCTAssertTrue(saved)
        XCTAssertThrowsError(try chosen.checkedEpoch(current: chosen, outbox: box))
    }

    func testContextCannotOvertakeRestoredMessagesInTheSameChat() async throws {
        let f = try fixture()
        let pending = try prompt()
        try await f.disk.save([pending])
        let box = PhoneOutbox(disk: f.disk)
        XCTAssertFalse(box.canSendContext(pending.key, pending.fingerprint))
        await box.load()
        XCTAssertFalse(box.canSendContext(pending.key, pending.fingerprint))
        XCTAssertTrue(box.canSendContext(PaneKey(device: "test", pane: "other"), pending.fingerprint))
    }

    func testUnlockAndRetryRecoverWithoutOfferingDiscardOrChangingBytes() async throws {
        let f = try fixture()
        let pending = try prompt()
        try await f.disk.save([pending])
        let original = try Data(contentsOf: f.file)
        f.locked.withLock { $0 = true }
        let box = PhoneOutbox(disk: f.disk)
        await box.load()
        XCTAssertFalse(box.loaded)
        XCTAssertNil(box.unreadable)
        XCTAssertNotNil(box.problem)
        let saved = await box.enqueue(pending)
        XCTAssertFalse(saved)
        XCTAssertEqual(try Data(contentsOf: f.file), original)

        f.locked.withLock { $0 = false }
        await box.load()
        XCTAssertNil(box.problem)
        XCTAssertEqual(box.items(pending.key, pending.fingerprint), [pending])
        XCTAssertEqual(try Data(contentsOf: f.file), original)
    }

    func testCorruptionSurvivesRetryAndRelaunchUntilConfirmedDiscard() async throws {
        let f = try fixture()
        let message = try prompt(uncertain: false)
        try await f.disk.save([message])
        var damaged = try Data(contentsOf: f.file)
        damaged[damaged.count - 1] ^= 1
        try damaged.write(to: f.file)
        let box = PhoneOutbox(disk: f.disk)
        await box.load()
        XCTAssertNotNil(box.unreadable)
        let saved = await box.enqueue(message)
        XCTAssertFalse(saved)
        let relaunched = PhoneOutbox(disk: f.disk)
        await relaunched.load()
        let confirmed = try XCTUnwrap(relaunched.unreadable)
        XCTAssertEqual(try Data(contentsOf: f.file), damaged)
        XCTAssertNotNil(f.key.withLock { $0 })

        await relaunched.discardUnreadable(confirmed)
        XCTAssertTrue(relaunched.loaded)
        XCTAssertNil(relaunched.unreadable)
        XCTAssertFalse(FileManager.default.fileExists(atPath: f.file.path))
        XCTAssertNil(f.key.withLock { $0 })
        let accepted = await relaunched.enqueue(message)
        XCTAssertTrue(accepted)
        let persisted = try await f.disk.read()
        XCTAssertEqual(persisted, [message])
    }

    func testChangedOrReplacedMalformedPayloadRequiresFreshConfirmation() async throws {
        let f = try fixture()
        let key = SymmetricKey(size: .bits256)
        f.key.withLock { $0 = key.withUnsafeBytes { Data($0) } }
        let badPlist = try XCTUnwrap(AES.GCM.seal(Data("invalid".utf8), using: key).combined)
        try badPlist.write(to: f.file)
        let box = PhoneOutbox(disk: f.disk)
        await box.load()
        let old = try XCTUnwrap(box.unreadable)
        try badPlist.write(to: f.file, options: .atomic)
        await box.discardUnreadable(old)
        let replacement = try XCTUnwrap(box.unreadable)
        XCTAssertNotEqual(old, replacement)
        XCTAssertEqual(try Data(contentsOf: f.file), badPlist)
        let changed = Data([0, 1, 2])
        try changed.write(to: f.file)
        await box.discardUnreadable(replacement)
        XCTAssertEqual(try Data(contentsOf: f.file), changed)
        XCTAssertFalse(box.loaded)
        XCTAssertNotNil(box.unreadable)
    }

    func testDiscardRechecksKeyAndPreservesRecoveredUncertainMessage() async throws {
        let f = try fixture()
        let pending = try prompt()
        try await f.disk.save([pending])
        let original = try Data(contentsOf: f.file)
        let key = f.key.withLock { value in
            defer { value = nil }
            return value
        }
        let box = PhoneOutbox(disk: f.disk)
        await box.load()
        let confirmed = try XCTUnwrap(box.unreadable)
        f.key.withLock { $0 = key }
        await box.discardUnreadable(confirmed)
        XCTAssertNil(box.unreadable)
        XCTAssertEqual(box.items(pending.key, pending.fingerprint), [pending])
        XCTAssertEqual(try Data(contentsOf: f.file), original)
    }

    func testLockDuringDiscardInvalidatesConfirmationUntilRetry() async throws {
        let f = try fixture()
        let damaged = Data([42])
        try damaged.write(to: f.file)
        let box = PhoneOutbox(disk: f.disk)
        await box.load()
        let stale = try XCTUnwrap(box.unreadable)
        f.locked.withLock { $0 = true }
        await box.discardUnreadable(stale)
        XCTAssertFalse(box.loaded)
        XCTAssertNil(box.unreadable)
        f.locked.withLock { $0 = false }
        await box.discardUnreadable(stale)
        XCTAssertEqual(try Data(contentsOf: f.file), damaged)
        await box.load()
        XCTAssertNotNil(box.unreadable)
    }

    func testInPlaceRecoveryDuringKeyReadSurvivesConfirmation() async throws {
        let f = try fixture()
        let pending = try prompt()
        try await f.disk.save([pending])
        let original = try Data(contentsOf: f.file)
        try Data([1, 2]).write(to: f.file)
        let restore = Mutex(false)
        let disk = OutboxDisk(directory: f.folder, readKey: {
            if restore.withLock({ $0 }) { try original.write(to: f.file) }
            return f.key.withLock { $0 }
        }, writeKey: { value in f.key.withLock { $0 = value } })
        let box = PhoneOutbox(disk: disk)
        await box.load()
        let stale = try XCTUnwrap(box.unreadable)
        restore.withLock { $0 = true }
        await box.discardUnreadable(stale)
        XCTAssertEqual(try Data(contentsOf: f.file), original)
        XCTAssertNil(box.unreadable)
        restore.withLock { $0 = false }
        await box.load()
        XCTAssertEqual(box.items(pending.key, pending.fingerprint), [pending])
    }

    func testTransientFileFailureOnlyOffersRetryAndMissingFileStartsEmpty() async throws {
        let f = try fixture()
        try FileManager.default.createDirectory(at: f.file, withIntermediateDirectories: false)
        let box = PhoneOutbox(disk: f.disk)
        await box.load()
        XCTAssertFalse(box.loaded)
        XCTAssertNotNil(box.problem)
        XCTAssertNil(box.unreadable)
        try FileManager.default.removeItem(at: f.file)
        await box.load()
        XCTAssertTrue(box.loaded)
        XCTAssertNil(box.problem)
        let pending = try prompt()
        let saved = await box.enqueue(pending)
        XCTAssertTrue(saved)
        let persisted = try await f.disk.read()
        XCTAssertEqual(persisted, [pending])
    }

    func testStaleConfirmationCannotEraseAnEnqueue() async throws {
        let f = try fixture()
        try Data([1]).write(to: f.file)
        let box = PhoneOutbox(disk: f.disk)
        await box.load()
        let stale = try XCTUnwrap(box.unreadable)
        let pending = try prompt()
        let next = try prompt(uncertain: false)
        try await f.disk.save([pending])

        async let saved = box.enqueue(next)
        async let discarded: Void = box.discardUnreadable(stale)
        let (accepted, _) = await (saved, discarded)
        XCTAssertTrue(accepted)
        await box.discardUnreadable(stale)
        let persisted = try await f.disk.read()
        XCTAssertEqual(persisted, [pending, next])
        XCTAssertEqual(box.items(pending.key, pending.fingerprint), persisted)
    }
}
