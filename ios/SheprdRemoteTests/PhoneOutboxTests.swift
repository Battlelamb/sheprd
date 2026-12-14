import SheprdRemoteCore
import XCTest
@testable import SheprdRemote

final class PhoneOutboxTests: XCTestCase {
    private func message() throws -> PhonePrompt {
        let cursor = Cursor(epoch: UUID(), seq: 3)
        return PhonePrompt(key: PaneKey(device: "phone", pane: "chat"),
                           fingerprint: try XCTUnwrap(Fingerprint(String(repeating: "ab", count: 32))),
                           cursor: cursor, target: .init(Transcript(agent: "Agent"), cursor),
                           text: "same", pictures: [Data([1, 2])])
    }

    func testRestartPreservesIdentityOrderAndUncertainty() throws {
        var first = try message()
        first.uncertain = true
        first.created = Date(timeIntervalSinceNow: -90000)
        let second = try message()
        let data = try PropertyListEncoder().encode([first, second])
        let restored = try PropertyListDecoder().decode([PhonePrompt].self, from: data)
        XCTAssertEqual(restored.map(\.id), [first.id, second.id])
        XCTAssertNotEqual(first.id, second.id)
        XCTAssertTrue(restored[0].uncertain)
        XCTAssertTrue(restored[0].stale)
        XCTAssertFalse(restored[1].uncertain)
        XCTAssertEqual(restored[0].pictures, first.pictures)
    }

    func testSubmittingDoesNotPublishAnEmptyDraft() {
        let old = Draft(text: "submitted", editor: UUID())
        var sync = DraftSync(afterSubmitting: old)
        XCTAssertNil(sync.observe(old, typed: ""))
        XCTAssertNil(sync.edited(""))
        let other = Draft(text: "newer", editor: UUID())
        XCTAssertEqual(sync.observe(other, typed: ""), "newer")
        XCTAssertNotNil(sync.edited("next message"))
    }

    func testAutomaticDeliveryRechecksTheLiveSession() throws {
        var item = try message()
        item.pictures = []
        var live = item.cursor
        var chat = Transcript(agent: "Agent")
        chat.status = .idle
        chat.promptDelivery = true
        func resumes() -> Bool { item.mayResume(chat: chat, live: live, secondsOffline: 5) }
        XCTAssertTrue(resumes())
        XCTAssertFalse(item.mayResume(chat: chat, live: live, secondsOffline: 31))
        item.created = Date(timeIntervalSinceNow: -31)
        XCTAssertFalse(resumes())
        item.created = Date()
        live.seq += 1
        XCTAssertFalse(resumes())
        live = item.cursor
        item.uncertain = true
        XCTAssertFalse(resumes())
        item.uncertain = false
        chat.autoAccept = true
        XCTAssertFalse(resumes())
        chat.autoAccept = false
        chat.agent = "Someone else"
        XCTAssertFalse(resumes())
        chat.agent = "Agent"
        item.text = "/reset"
        XCTAssertFalse(resumes())
    }

    func testLocalEditCreatesFreshAttemptAndKeepsDraftAndOriginal() throws {
        var item = try message()
        item.draftEditor = UUID()
        let changed = try XCTUnwrap(item.revised(text: "edited", pictures: [Data([3])]))
        XCTAssertNotEqual(item.id, changed.id)
        XCTAssertEqual(item.pictures, [Data([1, 2])])
        XCTAssertEqual(changed.pictures, [Data([3])])
        XCTAssertNil(changed.draftEditor)
        XCTAssertEqual(changed.created, item.created)
        XCTAssertEqual(changed.target, item.target)
        item.uncertain = true
        XCTAssertNil(item.revised(text: "blocked", pictures: []))
    }

    @MainActor
    func testQueuedEditKeepsItsCopyOnlyForTheOriginalRevision() async {
        let original = Queued(text: "Original", held: true, editToken: UUID())
        let edit = QueueEdit(queued: original)
        edit.text = "Separate edit"
        XCTAssertTrue(edit.matches([original]))
        var live = original
        live.steered = true
        XCTAssertFalse(edit.matches([live]))
        live.steered = false
        live.editToken = UUID()
        XCTAssertFalse(edit.matches([live]))
        XCTAssertFalse(edit.matches([]))
        XCTAssertEqual(edit.text, "Separate edit")
        XCTAssertEqual(original.text, "Original")
        let legacy = Queued(text: "Older host")
        XCTAssertFalse(QueueEdit(queued: legacy).matches([legacy]))
    }

    func testOutboxLimitsAndExpiry() throws {
        var item = try message()
        XCTAssertTrue(PhonePrompt.valid(Array(repeating: item, count: 10)))
        XCTAssertFalse(PhonePrompt.valid(Array(repeating: item, count: 11)))
        item.created = Date(timeIntervalSinceNow: -8 * 86400)
        XCTAssertTrue(item.expired)
        item.pictures = [Data(count: 3_500_001)]
        XCTAssertFalse(PhonePrompt.valid([item]))
    }
}
