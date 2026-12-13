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

    func testWatchIsScopedToOneConversationAndNeverFallsBack() throws {
        let chat = AutomationConversation(id: "1234567890abcdef99", pane: "p2", agent: "codex", label: "Sync")
        let target = AutomationInventory.Target(id: "t", workspace: "s", repo: "/repo", label: "Lumen",
            cwd: "/repo/wt", branch: "fix", chats: [chat])
        let inventory = AutomationInventory(scripts: [], targets: [target], repos: ["/repo"],
            running: true, paused: false, today: 0, limit: 1000, agents: 1)
        let watch = AutomationWatch(slug: "lumen/desktop", number: 482, reviews: false)
        XCTAssertNil(inventory.watchDraft(pane: "p1", watch: watch))
        let draft = try XCTUnwrap(inventory.watchDraft(pane: "p2", watch: watch))
        XCTAssertEqual(draft.name, "watch-1234567890abcdef-482")
        XCTAssertEqual(draft.binding, target.destination(chat: chat.id, watch: watch))
        XCTAssertNil(target.destination()?.chat)
        let wire = try JSONEncoder().encode(draft)
        XCTAssertEqual(try JSONDecoder().decode(AutomationDraft.self, from: wire), draft)
        XCTAssertFalse(AutomationWatch(slug: "x/y", number: 1, checks: false, reviews: false,
                                       conflicts: false, merged: false).selected)
    }

    func testQueuedRunWaitsForManualHistoryAndEventuallyStopsPolling() throws {
        let previous = AutomationRun(id: 42, started: 1, state: "completed", reason: "manual",
                                     step: nil, finished: nil, tokens: nil, detail: nil, trigger: nil)
        let scheduled = AutomationRun(id: 43, started: 2, state: "running", reason: "schedule",
                                      step: 1, finished: nil, tokens: nil, detail: nil, trigger: nil)
        var pending = PendingAutomationRun(previous: 42)
        pending = try XCTUnwrap(pending.afterRefresh([previous, scheduled]))
        XCTAssertTrue(pending.waiting)
        XCTAssertNil(pending.afterRefresh([AutomationRun(id: 44, started: 3, state: "completed", reason: "manual",
                                                        step: nil, finished: 4, tokens: nil, detail: nil, trigger: nil)]))
        for _ in 0..<10 { pending = try XCTUnwrap(pending.afterRefresh([])) }
        XCTAssertFalse(pending.waiting)
    }
}
