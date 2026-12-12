import SheprdRemoteCore
import XCTest
@testable import SheprdRemote

@MainActor
final class AgentLabelDraftTests: XCTestCase {
    private let key = PaneKey(device: DemoData.studio.device, pane: "c1")

    func testFilterMatchesWholeLabelInEitherScopeIgnoringCase() throws {
        let space = try XCTUnwrap(DemoData.home(of: key.device)?.workspaces.first)
        XCTAssertTrue(space.matchesAgentLabel(nil, agent: nil))
        XCTAssertTrue(space.matchesAgentLabel("WIDGETS", agent: nil))
        XCTAssertTrue(space.matchesAgentLabel("ready for QA", agent: ["Ready for QA"]))
        XCTAssertFalse(space.matchesAgentLabel("QA", agent: ["Ready for QA"]))
        XCTAssertFalse(space.matchesAgentLabel("Widget", agent: nil))
        XCTAssertFalse(space.matchesAgentLabel("forecast", agent: nil))
    }

    func testSearchAndSaveOnlyTheChangedSection() throws {
        var home = try XCTUnwrap(DemoData.home(of: key.device))
        let index = try XCTUnwrap(home.workspaces[0].chats.firstIndex { $0.pane == key.pane })
        home.workspaces[0].chats[index].labelTarget = "original"
        var draft = try XCTUnwrap(AgentLabelDraft(key: key, host: "Studio", home: home))
        home.workspaces[0].chats[index].labelTarget = "reused"
        XCTAssertNil(draft.edit)
        XCTAssertEqual(draft.suggestions(for: .agent, matching: " idg "), ["Widgets"])
        XCTAssertTrue(draft.suggestions(for: .worktree, matching: "WIDGETS").isEmpty)
        XCTAssertEqual(draft.suggestions(for: .agent, matching: "rel"), ["Release"])
        draft.agent = ["Review"]
        let edit = try XCTUnwrap(draft.edit)
        XCTAssertEqual(edit.pane, key.pane)
        XCTAssertEqual(edit.target, "original")
        XCTAssertNil(edit.worktree)
        XCTAssertEqual(edit.agent?.before, [])
        XCTAssertEqual(edit.agent?.after, ["Review"])
        draft.apply(to: &home)
        XCTAssertEqual(home.workspaces[0].chats.first { $0.pane == "c1" }?.labels, ["Review"])
        XCTAssertEqual(home.workspaces[0].labels, ["Widgets"])
    }

    func testWorktreeOnlyEditCarriesOriginalTerminalIdentity() throws {
        var home = try XCTUnwrap(DemoData.home(of: key.device))
        let terminal = PaneKey(device: key.device, pane: "p3")
        home.workspaces[0].terminals[0].agent = try JSONDecoder().decode(
            Home.TerminalRow.DetectedAgent.self,
            from: Data(#"{"pane":"p3","status":"working","label_target":"first-boot"}"#.utf8)
        )
        var draft = try XCTUnwrap(AgentLabelDraft(key: terminal, host: "Studio", home: home))
        draft.shared = []
        let edit = try XCTUnwrap(draft.edit)
        XCTAssertEqual(edit.target, "first-boot")
        XCTAssertNil(edit.agent)
    }

    func testSharedLabelsFollowFolderAndDistribution() throws {
        var home = try XCTUnwrap(DemoData.home(of: key.device))
        var space = home.workspaces[0]
        space.chats = []
        space.id = "herdr:other:w1"
        var wsl = space
        wsl.id = "herdr:other@Ubuntu:w1"
        var branch = space
        branch.id = "w2"
        branch.cwd = "/different"
        home.workspaces = [home.workspaces[0], space, wsl, branch]
        var draft = try XCTUnwrap(AgentLabelDraft(key: key, host: "Studio", home: home))
        XCTAssertEqual(draft.count, 2)
        draft.shared = []
        XCTAssertNil(draft.edit?.agent)
        draft.apply(to: &home)
        XCTAssertEqual(home.workspaces.map { $0.labels ?? [] }, [[], [], ["Widgets"], ["Widgets"]])
        for id in ["herdr:other:core:terminals", "tmux:chats"] {
            home.workspaces[0].id = id
            XCTAssertFalse(try XCTUnwrap(AgentLabelDraft(key: key, host: "Studio", home: home)).canShare)
        }
    }

    func testPrintableUnicodeMatchesHostLimits() {
        XCTAssertEqual(AgentLabelDraft.clean("  In   review  "), "In review")
        XCTAssertNil(AgentLabelDraft.clean(" \t"))
        XCTAssertNil(AgentLabelDraft.clean("test\nlabel"))
        let full = String(repeating: "😀", count: 24)
        XCTAssertEqual(AgentLabelDraft.clean(full), full)
        XCTAssertNil(AgentLabelDraft.clean(full + "😀"))
    }
}
