import SheprdRemoteCore
import XCTest
@testable import SheprdRemote

/// What a quick question's answer opens by itself, on the demo's computers.
@MainActor
final class QuickAskTests: XCTestCase {
    private let asked = NewWorkspaceRequest(cwd: "/", agent: "claude", separate: true, find: .init(places: "", ask: true))

    private func answer(_ text: String, entry: UInt64 = 2) -> Transcript {
        var transcript = Transcript(agent: "Claude")
        transcript.status = .idle
        transcript.entries = [
            Entry(id: 1, kind: .user(text: "open it", files: 0)),
            Entry(id: EntryId(entry), kind: .agent(text: text)),
        ]
        return transcript
    }

    func testALoneLinkOpensOnceAndOnlyInAChatAskedHere() throws {
        let model = AppModel()
        model.startDemo()
        let machine = try XCTUnwrap(model.fleet.machines.first { $0.home?.workspaces.isEmpty == false })
        let workspace = try XCTUnwrap(machine.home?.workspaces.first)
        let key = PaneKey(device: machine.id, pane: "ask")
        let segment = try XCTUnwrap(workspace.id.addingPercentEncoding(withAllowedCharacters: .alphanumerics))
        let link = "[It](sheprd://workspace/\(segment))"
        let created = try JSONDecoder().decode(Created.self, from: Data(#"{"workspace":"w","pane":"ask","prompted":true,"started":true}"#.utf8))

        // Any other chat's link waits for a tap, a search's finder included.
        model.followAnswer(in: answer(link), of: key)
        XCTAssertNil(model.pendingWorkspace)
        var search = asked
        search.find?.ask = nil
        model.noteAsked(created, of: search, device: machine.id)
        model.followAnswer(in: answer(link), of: key)
        XCTAssertNil(model.pendingWorkspace)

        model.noteAsked(created, of: asked, device: machine.id)
        model.followAnswer(in: answer("Maybe " + link), of: key)
        XCTAssertNil(model.pendingWorkspace)
        var typing = answer(link)
        typing.draft = Draft(text: "no, the")
        model.followAnswer(in: typing, of: key)
        XCTAssertNil(model.pendingWorkspace)

        model.followAnswer(in: answer(link), of: key)
        XCTAssertEqual(model.pendingWorkspace, WorkspaceKey(device: machine.id, workspace: workspace.id))

        // Coming back to the chat does not open it again; the next answer does.
        model.pendingWorkspace = nil
        model.followAnswer(in: answer(link), of: key)
        XCTAssertNil(model.pendingWorkspace)
        model.followAnswer(in: answer(link, entry: 4), of: key)
        XCTAssertNotNil(model.pendingWorkspace)
    }

    func testALinkWaitsForATapWhenAgentsMayNotOpenScreens() throws {
        let model = AppModel()
        model.startDemo()
        let machine = try XCTUnwrap(model.fleet.machines.first { $0.home?.workspaces.isEmpty == false })
        let workspace = try XCTUnwrap(machine.home?.workspaces.first)
        let segment = try XCTUnwrap(workspace.id.addingPercentEncoding(withAllowedCharacters: .alphanumerics))
        let key = PaneKey(device: machine.id, pane: "ask")
        let created = try JSONDecoder().decode(Created.self, from: Data(#"{"pane":"ask","prompted":true}"#.utf8))
        model.noteAsked(created, of: asked, device: machine.id)
        model.agents.set(false, for: machine.computer, fleet: model.fleet)
        defer { model.agents.set(true, for: machine.computer, fleet: model.fleet) }
        model.followAnswer(in: answer("[It](sheprd://workspace/\(segment))"), of: key)
        XCTAssertNil(model.pendingWorkspace)
    }

    /// The demo refuses every question: it says why and keeps the words.
    func testAQuestionThatDoesNotGoKeepsItsWords() async throws {
        let model = AppModel()
        model.startDemo()
        let device = try XCTUnwrap(model.fleet.machines.first?.id)
        let options = try await model.fleet.newOptions(device)
        let agent = try XCTUnwrap(options.agents.first)
        model.quick.draft = "Which flags? "
        model.sendQuestion(on: device, options: options, agent: agent, project: nil)
        XCTAssertTrue(model.quick.sending)
        for _ in 0..<200 where model.quick.sending { try await Task.sleep(for: .milliseconds(10)) }
        XCTAssertFalse(model.quick.sending)
        XCTAssertNotNil(model.quick.problem)
        XCTAssertEqual(model.quick.sent, 0)
        XCTAssertEqual(model.quick.draft, "Which flags? ")
        // Nothing else says so, as the composer is closed.
        XCTAssertEqual(model.notice?.hasSuffix("Your question is still in Ask."), true)
    }

    func testOnlyTheSameWordsAreLetGoAndANewDraftIsNeverReplaced() {
        let quick = QuickAsk()
        quick.draft = "Which flags?\n"
        quick.took("Which flags?")
        XCTAssertEqual(quick.draft, "")
        // Its chat could not be made.
        quick.restore("Which flags?")
        XCTAssertEqual(quick.draft, "Which flags?")
        quick.draft = "Another"
        quick.took("Which flags?")
        XCTAssertEqual(quick.draft, "Another")
        quick.restore("Which flags?")
        XCTAssertEqual(quick.draft, "Another")
    }
}
