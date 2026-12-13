import XCTest
@testable import SheprdRemote

final class MoveChatTests: XCTestCase {
    func testExplicitCloneConsentAndCancelBoundary() throws {
        let req = MoveRequest(action: "start", pane: "core:test", job: "test", choice: 1, clone: false)
        let json = try JSONSerialization.jsonObject(with: JSONEncoder().encode(req)) as? [String: Any]
        XCTAssertEqual(json?["clone"] as? Bool, false)
        XCTAssertNil(json?["repository"])
        for phase in ["checking", "copying", "cancelling", "verifying", "activating", "done", "uncertain"] {
            let reply = try JSONDecoder().decode(MoveReply.self, from: Data("{\"phase\":\"\(phase)\"}".utf8))
            XCTAssertEqual(reply.canCancel, ["checking", "copying"].contains(phase))
            XCTAssertEqual(reply.running, ["checking", "copying", "cancelling", "verifying", "activating"].contains(phase))
        }
    }

    func testReviewIncludesNewFilesAndClone() throws {
        let response = """
        {"phase":"review","review":{"agent":"codex","bytes":512,"total":80,
        "messages":["You · Test"],"places":[{"repository":"/test/harbor","branch":"retry","clone":true}],
        "snapshot":{"head":"aaaa","origin":"git@example.invalid:t/harbor.git","branch":"retry",
        "commits":["a"],"staged":[],"unstaged":[],"new_files":["new"]}}}
        """
        let review = try XCTUnwrap(JSONDecoder().decode(MoveReply.self, from: Data(response.utf8)).review)
        XCTAssertEqual(review.snapshot.new_files, ["new"])
        XCTAssertEqual(review.total, 80)
        XCTAssertTrue(try XCTUnwrap(review.places.first).clone)
    }
}
