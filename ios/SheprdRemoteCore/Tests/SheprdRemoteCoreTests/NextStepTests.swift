import Testing
@testable import SheprdRemoteCore

/// The agent's suggested next message (`::next`): read like the
/// computer's `push/directives.rs` `next_step`, never shown, and offered
/// above the composer only once the turn is over.
@Suite struct NextStepTests {
    private func next(_ text: String) -> String? {
        nexts(text).first
    }

    private func nexts(_ text: String) -> [String] {
        let parsed = AgentMessage.parse(text).nextSteps
        // The quick scan the composer uses agrees with the full parse.
        #expect(AgentMessage.nextSteps(in: text) == parsed, "\(text)")
        #expect(AgentMessage.parse(text).next == parsed.first)
        return parsed
    }

    /// The Markdown the message shows, flattened.
    private func shown(_ text: String) -> String {
        AgentMessage.parse(text).parts.map { part -> String in
            switch part {
            case let .markdown(blocks), let .bubble(_, blocks): "\(blocks)"
            case let .interaction(item): item.title + "|" + item.body
            case let .cue(cue): cue.rawValue
            case let .buttons(row): row.map(\.markdown).joined(separator: " ")
            }
        }.joined(separator: " ")
    }

    @Test func aNextLineSuggestsItsTextAndIsHidden() {
        let text = "All tests pass.\n\n::next Commit and open a PR"
        #expect(next(text) == "Commit and open a PR")
        #expect(!shown(text).contains("::next"))
        #expect(!shown(text).contains("Commit and open"))
        #expect(next("Done.\n   ::next\tRun it  ") == "Run it")
    }

    @Test func upToThreeAreOfferedInTheOrderWritten() {
        let text = "Tests pass.\n::next Commit and open a PR\n::next Run it 50 times to confirm\n::next Apply the fix to iOS too"
        #expect(nexts(text) == ["Commit and open a PR", "Run it 50 times to confirm", "Apply the fix to iOS too"])
        #expect(!shown(text).contains("Run it 50"))
        #expect(nexts("::next First\nText\n::next Second") == ["First", "Second"])
        // One with no text, or too long, suggests nothing and is skipped.
        #expect(nexts("::next First\n::next\n::next Second") == ["First", "Second"])
        #expect(nexts("::next First\n::next " + String(repeating: "x", count: 201)) == ["First"])
    }

    @Test func moreThanThreeKeepsTheFirstThree() {
        #expect(nexts("::next A\n::next B\n::next C\n::next D\n::next E") == ["A", "B", "C"])
    }

    @Test func exactDuplicatesAreDroppedBeforeCounting() {
        #expect(nexts("::next A\n::next A\n::next B\n::next  A \n::next C\n::next D") == ["A", "B", "C"])
        // Only exact ones: case differs, so both stay.
        #expect(nexts("::next Run it\n::next run it") == ["Run it", "run it"])
    }

    @Test func oneInCodeAmongOthersIsNoSuggestion() {
        #expect(nexts("::next A\n```\n::next B\n```\n::next C") == ["A", "C"])
    }

    @Test func aBareOrTooLongOneIsHiddenButSuggestsNothing() {
        #expect(next("Done.\n::next") == nil)
        #expect(!shown("Done.\n::next").contains("::next"))
        let long = "::next " + String(repeating: "é", count: 201)
        #expect(next(long) == nil)
        #expect(shown(long) == "")
        // Two hundred characters, counted as Unicode scalars, still fit.
        let fits = String(repeating: "é", count: 200)
        #expect(next("::next " + fits) == fits)
    }

    @Test func codeIndentedOrLookalikeLinesAreNoSuggestion() {
        #expect(next("```\n::next Commit\n```") == nil)
        #expect(shown("```\n::next Commit\n```").contains("::next Commit"))
        #expect(next("~~~~\n::next Commit\n~~~~\nDone") == nil)
        #expect(next("    ::next Commit") == nil)
        #expect(next("\t::next Commit") == nil)
        #expect(next("::nextCommit") == nil)
        #expect(shown("::nextCommit").contains("::nextCommit"))
        #expect(next("Say ::next Commit") == nil)
    }

    @Test func insideABubbleOrInteractionItStillCountsAndHides() {
        let bubble = ":::slam\nShipped.\n::next Tag the release\n:::"
        #expect(next(bubble) == "Tag the release")
        #expect(!shown(bubble).contains("Tag the release"))
        let modal = ":::modal Pick one\nchoices: A | B\nBody text\n::next Merge it\n:::"
        #expect(next(modal) == "Merge it")
        #expect(!shown(modal).contains("Merge it"))
        #expect(AgentMessage.parse(modal).interactions.first?.body == "Body text")
    }

    @Test func aListRowLeavesItOut() {
        #expect(AgentMessage.rowLine("All tests pass. ::next Commit and open a PR") == "All tests pass.")
        #expect(AgentMessage.rowLine("::next") == "")
        #expect(AgentMessage.rowLine("Read ::nexty docs") == "Read ::nexty docs")
    }

    // MARK: When the composer offers it

    private func finished(_ entries: [Entry]) -> Transcript {
        var transcript = Transcript(agent: "Claude")
        transcript.status = .idle
        transcript.entries = entries
        return transcript
    }

    @Test func submittingWithAPhotoDismissesTheOriginalHints() throws {
        let chat = finished([Entry(id: 2, kind: .agent(text: "Done."))])
        let live = NextStep.Recommendations(hints: [.init(key: "job", label: "Fix CI", shortcut: nil)], passed: false)
        let offer = try #require(NextStep.offer(in: chat, live: live))
        var draft = NextStep.Draft(entry: offer.entry)
        draft.add(offer.suggestions(shortcuts: []), live: live)
        // During upload the composer clears before the transcript changes.
        #expect(NextStep.offer(in: chat, dismissed: draft.entry, live: live, hidden: draft.hintKeys) == nil)
        let fresh = NextStep.Recommendations(hints: [.init(key: "new", label: "Review", shortcut: nil)], passed: true)
        #expect(NextStep.offer(in: chat, dismissed: draft.entry, live: fresh, hidden: draft.hintKeys)?.texts == ["Review"])
    }

    @Test func liveSuggestionsChangeWithoutAnotherReply() {
        let transcript = finished([Entry(id: 2, kind: .agent(text: "Done."))])
        let failed = NextStep.Recommendations(hints: [.init(key: "job", label: "Fix CI", shortcut: "Fix CI")], passed: false)
        let shortcut = TextShortcut(id: "ci", title: "Fix CI", text: "Repair checks")
        #expect(NextStep.offer(in: transcript, live: failed, shortcuts: [shortcut])?.texts == ["shortcut:ci"])
        #expect(NextStep.offer(in: transcript, live: failed, hidden: ["job"]) == nil)
        #expect(NextStep.offer(in: transcript, dismissed: 2, live: failed, hidden: ["old"])?.texts == ["Fix CI"])
        let reply = finished([Entry(id: 2, kind: .agent(text: "Done.\n::next Fix CI\n::next A\n::next B"))])
        #expect(NextStep.offer(in: reply, live: failed)?.texts == ["Fix CI", "A", "B"])
        #expect(NextStep.offer(in: reply, live: .init(hints: [], passed: true))?.texts == ["A", "B"])
    }

    private let asked = Entry(id: 1, kind: .user(text: "Fix it", files: 0))
    private let answered = Entry(id: 2, kind: .agent(text: "Fixed.\n::next Commit and open a PR"))

    @Test func theLastAnswersSuggestionIsOfferedOnceTheTurnIsOver() {
        let transcript = finished([asked, answered, Entry(id: 3, kind: .thought(text: "…"))])
        #expect(NextStep.offer(in: transcript) == NextStep.Offer(entry: 2, texts: ["Commit and open a PR"]))
    }

    @Test func allOfTheLastAnswersSuggestionsAreOfferedBestFirst() {
        let three = Entry(id: 2, kind: .agent(text: "Fixed.\n::next Commit\n::next Run it again\n::next Port it"))
        let offer = NextStep.offer(in: finished([asked, three]))
        #expect(offer == NextStep.Offer(entry: 2, texts: ["Commit", "Run it again", "Port it"]))
        #expect(offer?.text == "Commit")
    }

    @Test func nothingIsOfferedOnceThePersonSpokeAgain() {
        #expect(NextStep.offer(in: finished([asked, answered, Entry(id: 3, kind: .user(text: "No", files: 0))])) == nil)
        let picture = ChatImage(data: "", mimeType: "image/png")
        #expect(NextStep.offer(in: finished([asked, answered, Entry(id: 3, kind: .image(author: .user, image: picture))])) == nil)
        // An agent's picture after it is no message of the person's.
        #expect(NextStep.offer(in: finished([asked, answered, Entry(id: 3, kind: .image(author: .agent, image: picture))]))?.entry == 2)
    }

    @Test func onlyTheLastAnswerCounts() {
        let later = Entry(id: 3, kind: .agent(text: "Also tidied the README."))
        #expect(NextStep.offer(in: finished([asked, answered, later])) == nil)
    }

    @Test func nothingIsOfferedWhileTheChatIsBusyOrReadOnly() {
        var working = finished([asked, answered])
        working.status = .working
        #expect(NextStep.offer(in: working) == nil)
        var asking = finished([asked, answered])
        asking.permissions = [Permission(id: 9, title: "Run?", options: [])]
        #expect(NextStep.offer(in: asking) == nil)
        var queued = finished([asked, answered])
        queued.queued = [Queued(text: "next")]
        #expect(NextStep.offer(in: queued) == nil)
        var readOnly = finished([asked, answered])
        readOnly.readOnly = true
        #expect(NextStep.offer(in: readOnly) == nil)
        var starting = finished([asked, answered])
        starting.status = .starting
        #expect(NextStep.offer(in: starting) == nil)
    }

    @Test func aDismissedSuggestionStaysAwayUntilTheNextAnswer() {
        let transcript = finished([asked, answered])
        #expect(NextStep.offer(in: transcript, dismissed: 2) == nil)
        let again = finished([
            asked, answered, Entry(id: 3, kind: .user(text: "Do it", files: 0)),
            Entry(id: 4, kind: .agent(text: "Committed.\n::next Merge the PR")),
        ])
        #expect(NextStep.offer(in: again, dismissed: 2) == NextStep.Offer(entry: 4, texts: ["Merge the PR"]))
    }

    @Test func aLineAsksWhenItsLastMarkIsAQuestionMark() {
        #expect(NextStep.question("Want me to start on step 1 + 2?") == true)
        #expect(NextStep.question("**Ship it?**  ") == true)
        #expect(NextStep.question("(or should I wait?)") == true)
        #expect(NextStep.question("He asked \u{201C}why?\u{201D}") == true)
        #expect(NextStep.question("続けますか？") == true)
        #expect(NextStep.question("Tests pass.") == false)
        #expect(NextStep.question("Is it? No, it is fine.") == false)
        #expect(NextStep.question("   ") == nil)
        #expect(NextStep.question("::next Commit") == nil)
        #expect(NextStep.question(":::slam") == nil)
        #expect(NextStep.question("    ::next Is it?") == true)
    }

    @Test func aReplyEndingWithAQuestionOffersYes() {
        #expect(AgentMessage.asks("Plan ready.\n\nWant me to start on step 1 + 2?"))
        #expect(AgentMessage.asks("**Ship it?**\n\n::wizz"))
        #expect(!AgentMessage.asks("Is that right? It is.\n"))
        #expect(!AgentMessage.asks("Does this compile?\n```rust\nfn main() {}\n```"))
        #expect(!AgentMessage.asks("```\nwhy?\n```"))
        #expect(AgentMessage.asks(":::loud Ship it? :::"))
        #expect(AgentMessage.asks(":::slam\nShip it? :::"))
        #expect(!AgentMessage.asks("Example:\n\n    Continue?"))
        #expect(!AgentMessage.asks("Example:\n\n\tContinue?"))
        #expect(AgentMessage.asks("Want me to\n    start?"))
        #expect(!AgentMessage.asks("Pick one.\n:::modal Deploy?\nWhich host?\n:::"))
        #expect(AgentMessage.asks(":::modal Deploy\nWhich host\n:::\nGo ahead?"))
        #expect(!AgentMessage.asks(":::slam ```text\nwhy?\n```\n:::"))

        let question = Entry(id: 4, kind: .agent(text: "Plan ready.\nWant me to start?"))
        #expect(NextStep.offer(in: finished([asked, question])) == NextStep.Offer(entry: 4, texts: ["Yes"], asks: true))
        #expect(NextStep.offer(in: finished([asked, question]), dismissed: 4) == nil)
        // The agent's own suggestions win over Yes.
        let own = Entry(id: 5, kind: .agent(text: "Which one?\n::next The first"))
        #expect(NextStep.offer(in: finished([asked, own])) == NextStep.Offer(entry: 5, texts: ["The first"]))
        // Yes comes before the computer's live suggestions.
        let live = NextStep.Recommendations(hints: [.init(key: "commit", label: "Commit", shortcut: nil)], passed: false)
        #expect(NextStep.offer(in: finished([asked, question]), live: live)?.texts == ["Yes", "Commit"])
    }
}
