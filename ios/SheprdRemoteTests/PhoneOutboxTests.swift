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
