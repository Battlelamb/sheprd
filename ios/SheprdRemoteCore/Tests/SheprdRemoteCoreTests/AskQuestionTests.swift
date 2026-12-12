import Foundation
import Testing
@testable import SheprdRemoteCore

/// A quick question: what is asked of the computer, and when its answer is
/// one link to open.
struct AskQuestionTests {
    private let options = NewOptions(
        agents: [AgentChoice(id: "claude", name: "Claude")], home: "/Users/me", recent: ["/code/app"], roots: [], asks: true
    )

    private func request(_ options: NewOptions, project: AskQuestion.Project? = nil) -> NewWorkspaceRequest? {
        AskQuestion.request(
            " Which flags?\nShort. ", options: options, agent: "claude", start: nil, project: project, branch: "calm-river", places: []
        )
    }

    @Test func asksInATemporaryChatOutsideAnyProject() throws {
        let asked = try #require(request(options))
        #expect(asked.cwd == "/Users/me")
        #expect(asked.separate == true)
        #expect(asked.branch.isEmpty)
        #expect(asked.prompt == "Which flags?\nShort.")
        #expect(asked.title == "Which flags?")
        let object = try #require(JSONSerialization.jsonObject(with: JSONEncoder().encode(asked)) as? [String: Any])
        #expect((object["find"] as? [String: Any])?["ask"] as? Bool == true)
    }

    @Test func anOlderComputerGetsAnOrdinaryChat() throws {
        var older = options
        older.asks = nil
        #expect(try #require(request(older)).find == nil)
        older.home = nil
        #expect(request(older) == nil)
    }

    @Test func aProjectGetsANewWorktree() throws {
        let asked = try #require(request(options, project: .init(label: "app", folder: "/code/app")))
        #expect(asked.cwd == "/code/app")
        #expect(asked.branch == "calm-river")
        #expect(asked.find == nil)
        #expect(asked.separate == nil)
    }

    @Test func onlyALoneScreenLinkOpens() {
        #expect(AskQuestion.link("[Analytics](sheprd://workspace/w1?on=ABABABABABABABAB)\n")?.absoluteString
            == "sheprd://workspace/w1?on=ABABABABABABABAB")
        #expect(AskQuestion.link("[fix [2206]](sheprd://chat/wF9%3Ap1)") != nil)
        for other in [
            "Here it is: [Analytics](sheprd://workspace/w1)",
            "[Analytics](sheprd://workspace/w1).",
            "[A](sheprd://workspace/w1) [B](sheprd://workspace/w2)",
            "[A](sheprd://workspace/w1)\n[B](sheprd://workspace/w2)",
            "[Site](https://example.org)",
            "[Pair](sheprd://pair/abc)",
            "sheprd://workspace/w1",
            "",
        ] {
            #expect(AskQuestion.link(other) == nil, "\(other)")
        }
    }

    @Test func opensOnlyTheFinishedAnswerToTheLastPrompt() {
        let link = "[Analytics](sheprd://workspace/w1)"
        var transcript = Transcript(agent: "Claude")
        transcript.status = .idle
        transcript.entries = [
            Entry(id: EntryId(1), kind: .user(text: "open analytics", files: 0)),
            Entry(id: EntryId(2), kind: .agent(text: "Let me look.")),
            Entry(id: EntryId(3), kind: .agent(text: link)),
        ]
        #expect(AskQuestion.answer(in: transcript)?.entry == EntryId(3))
        transcript.status = .working
        #expect(AskQuestion.answer(in: transcript) == nil)
        transcript.status = .idle
        // A new prompt: the earlier answer is no longer the last one.
        transcript.entries.append(Entry(id: EntryId(4), kind: .user(text: "thanks", files: 0)))
        #expect(AskQuestion.answer(in: transcript) == nil)
    }
}
