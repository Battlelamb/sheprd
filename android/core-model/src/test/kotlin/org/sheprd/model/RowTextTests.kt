package org.sheprd.model

import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Test

class RowTextTests {
    private val computer = DemoData.studio

    private fun workspace(
        label: String = "forecast",
        merged: Boolean = false,
    ) = Home.Workspace(
        id = "w1",
        label = label,
        cwd = "/Users/demo/$label",
        pullRequest = if (merged) {
            Home.PullRequest(number = 42L, url = "https://example.com/pull/42", tone = Home.PullRequest.Tone.MERGED)
        } else {
            null
        },
    )

    private fun chatItem(
        title: String = "Ship the widget fix",
        agent: String? = "claude",
        status: Home.AgentStatus = Home.AgentStatus.IDLE,
        summary: Home.Summary? = null,
        ws: Home.Workspace = workspace(),
    ) = ChatItem(
        computer = computer,
        workspace = ws,
        chat = Home.ChatRow(
            pane = "c1",
            tab = "t1",
            title = title,
            agent = agent,
            status = status,
            summary = summary,
        ),
    )

    private fun terminalItem(
        tabLabel: String = "tests",
        agentTitle: String? = "Run suite",
        preview: String? = "14 passed",
        status: Home.AgentStatus = Home.AgentStatus.IDLE,
    ) = TerminalItem(
        computer = computer,
        workspace = workspace(),
        terminal = Home.TerminalRow(
            tab = "t1",
            label = tabLabel,
            agent = Home.TerminalRow.DetectedAgent(
                name = "claude",
                status = status,
                pane = "p1",
                title = agentTitle,
                preview = preview,
            ),
        ),
    )

    @Test
    fun recentCountsOnlyDistinctHostsOfListedChatsAndTerminalAgents() {
        val chat = chatItem()
        val terminal = terminalItem()
        val other = terminal.copy(computer = DemoData.laptop.copy(name = computer.name))
        val third = chat.copy(computer = computer.copy(device = "third"))
        fun label(sort: AgentSort, chats: List<ChatItem>, agents: List<TerminalItem>) =
            AgentSort.organize(sort, chats, agents).single().countLabel

        assertEquals("4 on 3 hosts", label(AgentSort.RECENT, listOf(chat, third), listOf(terminal, other)))
        assertEquals("2", label(AgentSort.RECENT, listOf(chat), listOf(terminal)))
        assertEquals("2", label(AgentSort.PRIORITY, listOf(chat), listOf(other)))
    }

    @Test
    fun railStatusShowsOnlyActiveStatusesAndAskingOverridesToBlocked() {
        assertEquals(Home.AgentStatus.BLOCKED, RowText.railStatus(Home.AgentStatus.BLOCKED))
        assertEquals(Home.AgentStatus.WORKING, RowText.railStatus(Home.AgentStatus.WORKING))
        assertEquals(Home.AgentStatus.DONE, RowText.railStatus(Home.AgentStatus.DONE))
        assertNull(RowText.railStatus(Home.AgentStatus.IDLE))
        assertNull(RowText.railStatus(Home.AgentStatus.UNKNOWN))

        assertEquals(Home.AgentStatus.BLOCKED, RowText.railStatus(Home.AgentStatus.IDLE, asking = true))
        assertEquals(Home.AgentStatus.BLOCKED, RowText.railStatus(Home.AgentStatus.WORKING, asking = true))
        assertEquals(Home.AgentStatus.BLOCKED, RowText.railStatus(Home.AgentStatus.UNKNOWN, asking = true))
    }

    @Test
    fun unreadRailFollowsReadStateAcrossStatuses() {
        for (status in Home.AgentStatus.entries) {
            assertNull(RowText.unreadRail(status, unread = false))
            val expected = when (status) {
                Home.AgentStatus.IDLE, Home.AgentStatus.UNKNOWN -> Home.AgentStatus.DONE
                else -> status
            }
            assertEquals(expected, RowText.unreadRail(status, unread = true))
        }
    }

    @Test
    fun chatTitleFallsBackFromExplicitToFirstPromptToAgent() {
        assertEquals("Ship the widget fix", RowText.title(chatItem(title = "  Ship the widget fix  ")))

        val fromPrompt = chatItem(
            title = "",
            summary = Home.Summary(firstPrompt = "Fix :big[broken] layout"),
        )
        assertEquals("Fix broken layout", RowText.title(fromPrompt))

        val freshAgent = chatItem(
            title = "",
            agent = "claude",
            summary = Home.Summary(connected = true, status = TranscriptStatus.Idle),
        )
        assertEquals("New Claude chat", RowText.title(freshAgent))

        val freshUnnamed = chatItem(
            title = "",
            agent = null,
            summary = Home.Summary(connected = true, status = TranscriptStatus.Idle),
        )
        assertEquals("New chat", RowText.title(freshUnnamed))

        val finishedNoTitle = chatItem(
            title = "",
            agent = "codex",
            summary = Home.Summary(lastTurnEndedMs = 1_000L),
        )
        assertEquals("Codex", RowText.title(finishedNoTitle))
    }

    @Test
    fun chatDetailPrefersQuestionThenSummaryThenLastReply() {
        val question = Permission(callId = "call-1", id = 1L, title = "Run tests?")
        val withQuestionAndSummary = chatItem(
            summary = Home.Summary(
                question = question,
                rowSummary = Home.RowSummary.Ready("Old summary"),
                lastText = "Previous reply",
            ),
        )
        assertEquals(ChatDetail(ChatDetailKind.PLAIN, "Run tests?"), RowText.chatDetail(withQuestionAndSummary))

        val ready = chatItem(summary = Home.Summary(rowSummary = Home.RowSummary.Ready("Refactored rows")))
        assertEquals(ChatDetail(ChatDetailKind.SUMMARY, "Refactored rows"), RowText.chatDetail(ready))

        val pending = chatItem(summary = Home.Summary(rowSummary = Home.RowSummary.Pending))
        assertEquals(ChatDetail(ChatDetailKind.SUMMARY, "Summarizing…"), RowText.chatDetail(pending))

        val failed = chatItem(summary = Home.Summary(rowSummary = Home.RowSummary.Failed("rate limit")))
        assertEquals(ChatDetail(ChatDetailKind.SUMMARY_FAILED, "No summary: rate limit"), RowText.chatDetail(failed))

        val fresh = chatItem(title = "", summary = Home.Summary(connected = true, status = TranscriptStatus.Idle))
        assertEquals(ChatDetail(ChatDetailKind.PLAIN, "Waiting for your first prompt"), RowText.chatDetail(fresh))

        val workingEmpty = chatItem(status = Home.AgentStatus.WORKING, summary = Home.Summary(status = TranscriptStatus.Working))
        assertEquals(ChatDetail(ChatDetailKind.PLAIN, "Working…"), RowText.chatDetail(workingEmpty))

        val idleEmpty = chatItem(status = Home.AgentStatus.IDLE, summary = null)
        assertEquals(ChatDetail(ChatDetailKind.PLAIN, "No messages yet"), RowText.chatDetail(idleEmpty))

        // An action button's preview shows its label, not the directive.
        val button = chatItem(summary = Home.Summary(lastText = "Ready.\n::button[Install with OTA](https://x.test/ota)"))
        assertEquals(ChatDetail(ChatDetailKind.PLAIN, "Ready. Install with OTA"), RowText.chatDetail(button))
    }

    @Test
    fun terminalPreviewKeepsCustomTabNameWhenWorkspaceHidden() {
        val named = terminalItem(tabLabel = "tests", agentTitle = "Run suite", preview = "14 passed")
        assertEquals("tests · 14 passed", RowText.terminalPreview(named, showsWorkspace = false))
        assertEquals("14 passed", RowText.terminalPreview(named, showsWorkspace = true))

        val numbered = terminalItem(tabLabel = "2", agentTitle = "Run suite", preview = "14 passed")
        assertEquals("14 passed", RowText.terminalPreview(numbered, showsWorkspace = false))

        val duplicate = terminalItem(tabLabel = "Run suite", agentTitle = "Run suite", preview = "14 passed")
        assertEquals("14 passed", RowText.terminalPreview(duplicate, showsWorkspace = false))

        val noPreview = terminalItem(tabLabel = "tests", agentTitle = "Run suite", preview = null)
        assertEquals("tests", RowText.terminalPreview(noPreview, showsWorkspace = false))

        val workingFallback = terminalItem(tabLabel = "1", agentTitle = "Claude", preview = null, status = Home.AgentStatus.WORKING)
        assertEquals("Working…", RowText.terminalPreview(workingFallback, showsWorkspace = false))

        val idleFallback = terminalItem(tabLabel = "1", agentTitle = "Claude", preview = null, status = Home.AgentStatus.IDLE)
        assertEquals("Terminal", RowText.terminalPreview(idleFallback, showsWorkspace = true))
    }

    @Test
    fun placeVisibilityAndFooterPartsCollapseRedundantMetadata() {
        assertEquals(
            PlaceVisibility(showsWorkspace = false, showsComputer = false),
            RowText.placeVisibility(AgentSort.WORKSPACE, machineCount = 3, filteredByDevice = false),
        )
        assertEquals(
            PlaceVisibility(showsWorkspace = true, showsComputer = false),
            RowText.placeVisibility(AgentSort.COMPUTER, machineCount = 3, filteredByDevice = false),
        )
        assertEquals(
            PlaceVisibility(showsWorkspace = true, showsComputer = false),
            RowText.placeVisibility(AgentSort.PRIORITY, machineCount = 1, filteredByDevice = false),
        )
        assertEquals(
            PlaceVisibility(showsWorkspace = true, showsComputer = false),
            RowText.placeVisibility(AgentSort.RECENT, machineCount = 2, filteredByDevice = true),
        )
        assertEquals(
            PlaceVisibility(showsWorkspace = true, showsComputer = true),
            RowText.placeVisibility(AgentSort.PRIORITY, machineCount = 2, filteredByDevice = false),
        )

        val mergedParts = RowText.placeParts("Studio", workspace(label = "ship", merged = true), showsWorkspace = true, showsComputer = true)
        assertEquals(listOf(PlacePart("ship", merged = true), PlacePart("Studio", merged = false)), mergedParts)

        val hidden = RowText.placeParts("Studio", workspace(label = "ship"), showsWorkspace = false, showsComputer = false)
        assertEquals(emptyList<PlacePart>(), hidden)
    }

    @Test
    fun elapsedTimerFormatsMinutesAndHours() {
        assertEquals("0:00", RowText.elapsedTimerLabel(startedMs = 10_000L, nowMs = 5_000L))
        assertEquals("0:05", RowText.elapsedTimerLabel(startedMs = 10_000L, nowMs = 15_000L))
        assertEquals("1:35", RowText.elapsedTimerLabel(startedMs = 0L, nowMs = 95_000L))
        assertEquals("1:02:05", RowText.elapsedTimerLabel(startedMs = 0L, nowMs = 3_725_000L))
    }
}
