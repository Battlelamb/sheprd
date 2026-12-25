package org.sheprd.model

import kotlinx.serialization.json.boolean
import kotlinx.serialization.json.jsonArray
import kotlinx.serialization.json.jsonObject
import kotlinx.serialization.json.jsonPrimitive
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class NextStepTests {
    @Test
    fun suggestionsCombineInPickOrderWithShortcutTextAndNoRepeats() {
        val offer = NextStep(7, listOf("Test", "Review", "shortcut:ship"))
        val rows = listOf(NextSuggestion.plain("Test"), NextSuggestion.plain("Review"), NextSuggestion("Ship", "Commit\nPush", "ship"))
        val first = NextStep.Draft(7).add(listOf(rows.last()))
        assertEquals(rows.take(2), first.remaining(offer, rows))
        assertTrue(first.remaining(offer.copy(entry = 8), rows).isEmpty())
        val pair = first.add(listOf(rows.first()))
        assertEquals("Commit\nPush\nTest", pair.text)
        assertEquals(listOf(rows[1]), pair.remaining(offer, rows))
        assertEquals("Commit\nPush\nTest\nReview", pair.add(rows).text)
        assertEquals("Test\nReview\nCommit\nPush", NextStep.Draft(7).add(rows).text)
    }

    private fun visibleText(message: AgentMessage): String = message.parts.joinToString("\n") { part ->
        when (part) {
            is AgentMessage.Part.Markdown -> part.blocks.joinToString("\n") { it.toString() }
            is AgentMessage.Part.Bubble -> part.blocks.joinToString("\n") { it.toString() }
            is AgentMessage.Part.Interaction -> part.interaction.toString()
            is AgentMessage.Part.Cue -> part.cue.wire
            is AgentMessage.Part.Buttons -> part.buttons.joinToString("\n") { it.markdown }
        }
    }

    @Test
    fun parsesAndHidesTheNextLine() {
        val message = AgentMessage.parse("All tests pass.\n\n::next Commit and open a PR")
        assertEquals("Commit and open a PR", message.next)
        assertFalse(visibleText(message).contains("::next"))
        assertFalse(visibleText(message).contains("Commit and open"))
    }

    @Test
    fun offersUpToThreeSuggestionsInTheOrderWritten() {
        val message = AgentMessage.parse(
            "Tests pass.\n::next Commit and open a PR\n::next Run it 50 times to confirm\n::next Apply the fix to iOS too",
        )
        assertEquals(
            listOf("Commit and open a PR", "Run it 50 times to confirm", "Apply the fix to iOS too"),
            message.nextSteps,
        )
        assertEquals("Commit and open a PR", message.next)
        assertFalse(visibleText(message).contains("::next"))
        assertFalse(visibleText(message).contains("50 times"))

        // More than three keeps the first three; every line stays hidden.
        val four = AgentMessage.parse("Done.\n::next A\n::next B\n::next C\n::next Fourth")
        assertEquals(listOf("A", "B", "C"), four.nextSteps)
        assertFalse(visibleText(four).contains("Fourth"))

        // Exact duplicates are dropped before counting; case differs, so it is kept.
        assertEquals(
            listOf("A", "B", "a"),
            AgentMessage.parse("::next A\n::next  A \n::next B\n::next A\n::next a\n::next C").nextSteps,
        )

        // Fenced lines never count, even between offered ones.
        assertEquals(
            listOf("A", "B"),
            AgentMessage.parse("::next A\n```\n::next Code\n```\n::next B").nextSteps,
        )

        // A single suggestion is exactly as before.
        assertEquals(listOf("Only"), AgentMessage.parse("Done.\n::next Only").nextSteps)
        assertEquals(emptyList<String>(), AgentMessage.parse("Done.").nextSteps)
    }

    @Test
    fun firstSuggestionIsTheMainOneAndEmptyOrLongOnesAreHiddenButIgnored() {
        assertEquals("First", AgentMessage.parse("::next First\nText\n::next Second").next)
        assertEquals(listOf("First", "Second"), AgentMessage.parse("::next First\nText\n::next Second").nextSteps)
        val bare = AgentMessage.parse("Done.\n::next Push it\n::next")
        assertEquals("Push it", bare.next)
        assertFalse(visibleText(bare).contains("::next"))

        val long = "x".repeat(NextStep.MAX_CHARS + 1)
        val tooLong = AgentMessage.parse("Done.\n::next $long")
        assertNull(tooLong.next)
        assertFalse(visibleText(tooLong).contains("xxx"))
        assertEquals(listOf("Keep"), AgentMessage.parse("::next Keep\n::next $long").nextSteps)
        assertEquals(listOf("Keep"), AgentMessage.parse("::next\n::next $long\n::next Keep").nextSteps)

        // The limit counts characters, not UTF-16 units.
        val emoji = "🚀".repeat(NextStep.MAX_CHARS)
        assertEquals(emoji, AgentMessage.parse("::next $emoji").next)
    }

    @Test
    fun followsTheDirectiveLineRules() {
        assertEquals("Run it", AgentMessage.parse("   ::next   Run it  \r").next)
        assertEquals("Run it", AgentMessage.parse("::next\tRun it").next)
        assertNull(AgentMessage.parse("    ::next Indented is code").next)
        assertNull(AgentMessage.parse("\t::next Tab is not a directive").next)
        assertNull(AgentMessage.parse("::nextstep Not this").next)
        assertNull(AgentMessage.parse("Say ::next Not mid-line").next)
        assertNull(NextStep.fromLine("::nextstep"))
        assertEquals("", NextStep.fromLine("::next"))
        assertEquals("", NextStep.fromLine("::next   "))
    }

    @Test
    fun ignoresLinesInCodeFences() {
        val message = AgentMessage.parse("```\n::next In code\n```\n~~~~\n::next Tilde\n~~~~")
        assertNull(message.next)
        assertEquals(true, visibleText(message).contains("::next In code"))
        assertEquals("Outside", AgentMessage.parse("```\n::next In code\n```\n::next Outside").next)
    }

    @Test
    fun countsAndHidesLinesInsideBlocks() {
        val bubble = AgentMessage.parse(":::gentle\nShipped.\n::next Open the PR\n:::")
        assertEquals("Open the PR", bubble.next)
        assertFalse(visibleText(bubble).contains("Open the PR"))

        val card = AgentMessage.parse(":::progress Deploy\nstep: done\n::next Watch the logs\n:::")
        assertEquals("Watch the logs", card.next)
        assertFalse(visibleText(card).contains("Watch the logs"))

        val fencedInBubble = AgentMessage.parse(":::gentle\n```\n::next Code\n```\n:::")
        assertNull(fencedInBubble.next)
    }

    @Test
    fun rowLinesNeverShowTheSuggestion() {
        assertEquals("Done.", AgentMessage.rowLine("Done.\n::next Commit and open a PR"))
        // The daemon's excerpt is already flattened to one line.
        assertEquals("Tests pass.", AgentMessage.rowLine("Tests pass. ::next Commit and open a PR"))
        assertEquals("", AgentMessage.rowLine("::next Commit"))
        assertEquals("Use `::next` lines", AgentMessage.rowLine("Use `::next` lines"))
    }

    @Test
    fun submittingWithAPhotoDismissesTheOriginalHints() {
        val chat = idle(agent(2, "Done."))
        val live = Recommendations(listOf(Recommendations.Hint("job", "Fix CI")), false)
        val offer = requireNotNull(NextStep.shown(chat, true, live = live))
        val draft = NextStep.Draft(offer.entry).add(NextSuggestion.resolve(offer.suggestions, TextShortcuts()), live)
        assertNull(NextStep.shown(chat, false, live = live))
        assertNull(NextStep.shown(chat, true, dismissedEntry = draft.entry, live = live, hidden = draft.hintKeys))
        val fresh = Recommendations(listOf(Recommendations.Hint("new", "Review")), true)
        assertEquals("Review", NextStep.shown(chat, true, dismissedEntry = draft.entry, live = fresh, hidden = draft.hintKeys)?.text)
    }

    @Test
    fun liveHintsChangeWithoutAnotherReply() {
        val chat = idle(agent(2, "Done."))
        val failed = Recommendations(listOf(Recommendations.Hint("job", "Fix CI", "Fix CI")), false)
        val shortcuts = TextShortcuts(listOf(TextShortcut("ci", "Fix CI", "Repair checks")))
        assertEquals("shortcut:ci", NextStep.shown(chat, true, live = failed, shortcuts = shortcuts)?.text)
        assertNull(NextStep.shown(chat, true, live = failed, hidden = setOf("job")))
        assertEquals("Fix CI", NextStep.shown(chat, true, dismissedEntry = 2, live = failed, hidden = setOf("old"))?.text)
        val reply = idle(agent(2, "Done.\n::next Fix CI\n::next A\n::next B"))
        assertEquals(listOf("Fix CI", "A", "B"), NextStep.shown(reply, true, live = failed)?.suggestions)
        assertEquals(listOf("A", "B"), NextStep.shown(reply, true, live = Recommendations(emptyList(), true))?.suggestions)
    }

    private fun agent(id: Long, text: String) = Entry(id, EntryKind.Agent(text))
    private fun user(id: Long, text: String) = Entry(id, EntryKind.User(text))
    private fun tool(id: Long) = Entry(id, EntryKind.ToolEntry(callId = "c$id", title = "Run tests"))

    private fun idle(vararg entries: Entry) =
        Transcript(agent = "Claude", entries = entries.toList(), status = TranscriptStatus.Idle)

    @Test
    fun latestTakesTheLastAgentMessageUnlessThePersonAnswered() {
        val suggested = agent(2, "Done.\n::next Commit")
        assertEquals(NextStep(2, listOf("Commit")), NextStep.latest(listOf(user(1, "Fix"), suggested)))
        // Tool calls, thoughts, and turn ends after it are fine.
        assertEquals(
            NextStep(2, listOf("Commit")),
            NextStep.latest(
                listOf(
                    suggested,
                    tool(3),
                    Entry(4, EntryKind.Thought("hmm")),
                    Entry(5, EntryKind.TurnEntry(durationMs = 10, end = TurnEnd.entries.first())),
                ),
            ),
        )
        assertNull(NextStep.latest(listOf(suggested, user(3, "No, wait"))))
        assertNull(
            NextStep.latest(listOf(suggested, Entry(3, EntryKind.Image(Author.USER, ChatImage("AA==", "image/png"))))),
        )
        // Only the latest agent message counts.
        assertNull(NextStep.latest(listOf(suggested, tool(3), agent(4, "One more thing."))))
        assertNull(NextStep.latest(emptyList()))
    }

    @Test
    fun shownOnlyWhenTheTurnEndedAndTheComposerIsEmpty() {
        val chat = idle(user(1, "Fix"), agent(2, "Done.\n::next Commit"))
        assertEquals(NextStep(2, listOf("Commit")), NextStep.shown(chat, composerEmpty = true))

        assertNull(NextStep.shown(null, composerEmpty = true))
        assertNull(NextStep.shown(chat, composerEmpty = false))
        assertNull(NextStep.shown(chat, composerEmpty = true, dictating = true))
        assertNull(NextStep.shown(chat, composerEmpty = true, dismissedEntry = 2))
        assertEquals(NextStep(2, listOf("Commit")), NextStep.shown(chat, composerEmpty = true, dismissedEntry = 1))

        assertNull(NextStep.shown(chat.copy(status = TranscriptStatus.Working), composerEmpty = true))
        assertNull(NextStep.shown(chat.copy(status = TranscriptStatus.Starting), composerEmpty = true))
        assertNull(NextStep.shown(chat.copy(turn = Turn(startedMs = 1)), composerEmpty = true))
        assertNull(NextStep.shown(chat.copy(readOnly = true), composerEmpty = true))
        assertNull(
            NextStep.shown(chat.copy(permissions = listOf(Permission(id = 7, title = "Push?"))), composerEmpty = true),
        )
        assertNull(NextStep.shown(chat.copy(queued = listOf(Queued(id = "q", text = "Next"))), composerEmpty = true))
    }

    @Test
    fun theOfferCarriesEverySuggestionMainFirst() {
        val chat = idle(user(1, "Fix"), agent(2, "Done.\n::next Commit\n::next Push\n::next Deploy"))
        val shown = NextStep.shown(chat, composerEmpty = true)
        assertEquals(NextStep(2, listOf("Commit", "Push", "Deploy")), shown)
        assertEquals("Commit", shown?.text)
        // One dismissal hides them all.
        assertNull(NextStep.shown(chat, composerEmpty = true, dismissedEntry = 2))
    }

    @Test
    fun demoChatOffersASuggestion() {
        val transcript = DemoData.transcript("c1")
        assertEquals("Commit and open a PR", NextStep.shown(transcript, composerEmpty = true)?.text)
    }

    @Test
    fun everyPromptSaysTheAppShowsSuggestions() {
        val json = ChatCommand.Prompt("hi", listOf("upload-1")).toJsonObject()
        assertEquals("prompt", json["command"]!!.jsonPrimitive.content)
        val origin = json["origin"]!!.jsonObject
        assertEquals("phone_app", origin["device"]!!.jsonPrimitive.content)
        assertEquals("other", origin["via"]!!.jsonPrimitive.content)
        assertEquals(true, origin["suggests"]!!.jsonPrimitive.boolean)
        assertNull(ChatCommand.Cancel.toJsonObject()["origin"])
    }

    @Test
    fun creationRequestsEncodePromptOriginWithSuggestionsAndShortcuts() {
        val hints = listOf(ShortcutHint("commit-1", "Commit"))
        val ws = SheprdJson.parseToJsonElement(
            SheprdJson.encodeToString(
                NewWorkspaceRequest.serializer(),
                NewWorkspaceRequest(
                    cwd = "/repo",
                    agent = "antigravity",
                    prompt = "Fix it",
                    origin = PromptOrigin.phoneApp(hints),
                ),
            ),
        ).jsonObject
        val wsOrigin = ws["origin"]!!.jsonObject
        assertEquals("phone_app", wsOrigin["device"]!!.jsonPrimitive.content)
        assertEquals("other", wsOrigin["via"]!!.jsonPrimitive.content)
        assertEquals(true, wsOrigin["suggests"]!!.jsonPrimitive.boolean)
        assertNull(wsOrigin["spoken"])
        assertEquals(1, wsOrigin["shortcuts"]!!.jsonArray.size)
        assertEquals("commit-1", wsOrigin["shortcuts"]!!.jsonArray[0].jsonObject["id"]!!.jsonPrimitive.content)

        val chat = SheprdJson.parseToJsonElement(
            SheprdJson.encodeToString(
                NewChatRequest.serializer(),
                NewChatRequest(
                    agent = "antigravity",
                    prompt = "Fix it",
                    origin = PromptOrigin.phoneApp(),
                ),
            ),
        ).jsonObject
        val chatOrigin = chat["origin"]!!.jsonObject
        assertEquals("phone_app", chatOrigin["device"]!!.jsonPrimitive.content)
        assertEquals("other", chatOrigin["via"]!!.jsonPrimitive.content)
        assertEquals(true, chatOrigin["suggests"]!!.jsonPrimitive.boolean)
        assertNull(chatOrigin["shortcuts"])
    }

    @Test
    fun sealedAlertOffersNextOnlyOnFinishedTurns() {
        fun alert(kind: String, next: String) = SheprdJson.decodeFromString(
            SealedAlert.serializer(),
            """{"v":1,"kind":"$kind","computer":"9E92","pane":"w1","title":"Done","body":"B","next":"$next"}""",
        )
        assertEquals("Commit and open a PR", alert("turn_ended", "Commit and open a PR").nextStep)
        assertNull(alert("question", "Commit").nextStep)
        assertNull(alert("turn_ended", "  ").nextStep)
        assertNull(alert("turn_ended", "x".repeat(NextStep.MAX_CHARS + 1)).nextStep)
        assertNull(
            SheprdJson.decodeFromString(
                SealedAlert.serializer(),
                """{"v":1,"kind":"turn_ended","computer":"9E92","pane":"w1"}""",
            ).nextStep,
        )
    }

    @Test
    fun sealedAlertOffersMoreSuggestionsAfterTheMainOne() {
        fun alert(json: String) = SheprdJson.decodeFromString(SealedAlert.serializer(), json)
        val three = alert(
            """{"v":1,"kind":"turn_ended","computer":"9E92","pane":"w1","next":"Commit","more":["Push"," Deploy ","Push","Fourth"]}""",
        )
        assertEquals("Commit", three.nextStep)
        assertEquals(listOf("Commit", "Push", "Deploy"), three.nextSteps)
        val long = "x".repeat(NextStep.MAX_CHARS + 1)
        assertEquals(
            listOf("Commit", "Push"),
            alert("""{"v":1,"kind":"turn_ended","computer":"9E92","pane":"w1","next":"Commit","more":["","$long","Push"]}""").nextSteps,
        )
        // Older computers send no `more`: a single suggestion, as before.
        assertEquals(
            listOf("Commit"),
            alert("""{"v":1,"kind":"turn_ended","computer":"9E92","pane":"w1","next":"Commit"}""").nextSteps,
        )
        assertEquals(
            emptyList<String>(),
            alert("""{"v":1,"kind":"question","computer":"9E92","pane":"w1","next":"Commit","more":["Push"]}""").nextSteps,
        )
    }

    @Test
    fun notificationGivesTheMainSuggestionAndOtherActionsRoomFirst() {
        // Reply only: the main suggestion, Reply, then one other suggestion.
        assertEquals(2, NextStep.notificationSuggestions(offered = 3, otherActions = 1))
        // Reply and Open PR: only the main suggestion.
        assertEquals(1, NextStep.notificationSuggestions(offered = 3, otherActions = 2))
        assertEquals(1, NextStep.notificationSuggestions(offered = 1, otherActions = 1))
        assertEquals(3, NextStep.notificationSuggestions(offered = 3, otherActions = 0))
        assertEquals(1, NextStep.notificationSuggestions(offered = 2, otherActions = 5))
        assertEquals(0, NextStep.notificationSuggestions(offered = 0, otherActions = 1))
        assertEquals(
            "Done.\nNext: Commit\nOr: Push",
            NextStep.notificationBody("Done.", listOf("Commit", "Push")),
        )
        val long = "y".repeat(NextStep.ACTION_TITLE_CHARS + 1)
        assertEquals("↑ Send suggestion 2", NextStep.actionTitle(long, index = 1))
        assertEquals("↑ Push", NextStep.actionTitle("Push", index = 2))
    }

    @Test
    fun theNotificationShowsTheWholeSuggestionItsActionSends() {
        val long = "Commit, push over HTTPS, open the pull request against main, and watch CI"
        assertEquals("↑ Send next step", NextStep.actionTitle(long))
        assertEquals("Tests pass.\nNext: $long", NextStep.notificationBody("Tests pass.", long))
        assertEquals("↑ Commit and open a PR", NextStep.actionTitle("Commit  and open\na PR"))
        assertEquals("Tests pass.", NextStep.notificationBody("Tests pass.", null))
        val fits = "x".repeat(NextStep.ACTION_TITLE_CHARS)
        assertEquals("↑ $fits", NextStep.actionTitle(fits))
        assertEquals("↑ Send next step", NextStep.actionTitle(fits + "y"))
    }

    @Test
    fun aLineAsksWhenItsLastMarkIsAQuestionMark() {
        assertEquals(true, NextStep.question("Want me to start on step 1 + 2?"))
        assertEquals(true, NextStep.question("**Ship it?**  "))
        assertEquals(true, NextStep.question("(or should I wait?)"))
        assertEquals(true, NextStep.question("He asked \u201Cwhy?\u201D"))
        assertEquals(true, NextStep.question("続けますか？"))
        assertEquals(false, NextStep.question("Tests pass."))
        assertEquals(false, NextStep.question("Is it? No, it is fine."))
        assertNull(NextStep.question("   "))
        assertNull(NextStep.question("::next Commit"))
        assertNull(NextStep.question(":::slam"))
        assertEquals(true, NextStep.question("    ::next Is it?"))
    }

    @Test
    fun aReplyEndingWithAQuestionOffersYes() {
        assertTrue(NextStep.asks("Plan ready.\n\nWant me to start on step 1 + 2?"))
        assertTrue(NextStep.asks("**Ship it?**\n\n::wizz"))
        assertFalse(NextStep.asks("Is that right? It is.\n"))
        assertFalse(NextStep.asks("Does this compile?\n```rust\nfn main() {}\n```"))
        assertFalse(NextStep.asks("```\nwhy?\n```"))
        assertTrue(NextStep.asks(":::loud Ship it? :::"))
        assertTrue(NextStep.asks(":::slam\nShip it? :::"))
        assertFalse(NextStep.asks("Example:\n\n    Continue?"))
        assertFalse(NextStep.asks("Example:\n\n\tContinue?"))
        assertTrue(NextStep.asks("Want me to\n    start?"))
        assertFalse(NextStep.asks("Pick one.\n:::modal Deploy?\nWhich host?\n:::"))
        assertTrue(NextStep.asks(":::modal Deploy\nWhich host\n:::\nGo ahead?"))
        assertFalse(NextStep.asks(":::slam ```text\nwhy?\n```\n:::"))

        val question = idle(user(1, "Plan it"), agent(4, "Plan ready.\nWant me to start?"))
        assertEquals(NextStep(4, listOf("Yes"), asks = true), NextStep.shown(question, true))
        assertNull(NextStep.shown(question, true, dismissedEntry = 4))
        // The agent's own suggestions win over Yes.
        val own = idle(agent(5, "Which one?\n::next The first"))
        assertEquals(NextStep(5, listOf("The first")), NextStep.shown(own, true))
        // Yes comes before the computer's live suggestions.
        val live = Recommendations(listOf(Recommendations.Hint("commit", "Commit")), false)
        assertEquals(listOf("Yes", "Commit"), NextStep.shown(question, true, live = live)?.suggestions)
    }
}
