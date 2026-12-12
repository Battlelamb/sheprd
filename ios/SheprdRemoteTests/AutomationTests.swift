import XCTest
@testable import SheprdRemote

final class AutomationTests: XCTestCase {
    func testScopeOutcomeAndPermissionAreIndependent() throws {
        let url = URL(fileURLWithPath: #filePath).deletingLastPathComponent().deletingLastPathComponent()
            .appendingPathComponent("SheprdRemoteCore/Tests/SheprdRemoteCoreTests/Fixtures/v2/automations.json")
        let data = try JSONDecoder().decode(AutomationInventory.self, from: Data(contentsOf: url))
        let script = try XCTUnwrap(data.scripts.first)
        XCTAssertEqual(data.spaces(for: script).map(\.id), ["one"])
        XCTAssertEqual(script.status, "Stopped")
        XCTAssertEqual(script.next, 1830175200)
        XCTAssertNil(script.tokens)
        XCTAssertFalse(script.canRun, "Require the detail containing the plan")
        XCTAssertFalse(data.scripts[1].triggers[0].supportsRun)
        XCTAssertEqual(data.scripts[1].status, "Needs approval")
        XCTAssertFalse(data.scripts[2].canRun)
    }

    func testRunIntentPreservesOneTargetAndOperationIdentity() throws {
        let intent = AutomationIntent(request: AutomationRequest(action: "run", script: "preview", hash: "revision", trigger: 0, target: "one"))
        let encoded = try JSONEncoder().encode(intent)
        let json = try XCTUnwrap(JSONSerialization.jsonObject(with: encoded) as? [String: Any])
        let payload = try XCTUnwrap(json["request"] as? [String: Any])
        XCTAssertEqual(json["id"] as? String, intent.id.uuidString)
        XCTAssertEqual(payload["target"] as? String, "one")
        XCTAssertNil(payload["run"])
        XCTAssertNil(payload["draft"])
    }
}
