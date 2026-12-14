package org.sheprd.model

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class AgentLabelsTests {
    private val home = requireNotNull(DemoData.home(DemoData.studio.device))
    private val space = home.workspaces.first()
    private val row = HomeRow.Chat(ChatItem(DemoData.studio, space, space.chats.first { it.pane == "c1" }))
    private val draft = requireNotNull(AgentLabels.from(row))

    @Test
    fun labelsAreUniquePerScopeAndOnlyEditedSectionsAreSent() {
        assertNull(draft.edit)
        val library = AgentLabels.library(home) + "WIDGETS"
        assertEquals(listOf("Widgets"), draft.suggestions(AgentLabels.Scope.AGENT, library, " idg "))
        assertTrue(draft.suggestions(AgentLabels.Scope.WORKTREE, library, "idg").isEmpty())
        val edited = draft.copy(agent = listOf("Review"))
        val change = requireNotNull(edited.edit)
        assertEquals("c1", change.pane)
        assertNull(change.worktree)
        assertEquals(LabelEdit.Change(emptyList(), listOf("Review")), change.agent)
        assertEquals(listOf("Widgets"), edited.applyTo(home).workspaces.first().labels)
    }

    @Test
    fun labelsFollowTheCheckoutButNotOtherBranchesOrDistributions() {
        val copy = space.copy(id = "herdr:other:w1", chats = emptyList())
        val other = space.copy(id = "herdr:other@Ubuntu:w1", chats = emptyList())
        val group = home.copy(workspaces = listOf(space, copy, other, space.copy(cwd = "/other", chats = emptyList())))
        val updated = draft.copy(shared = emptyList()).applyTo(group)
        assertEquals(listOf(emptyList(), emptyList(), listOf("Widgets"), listOf("Widgets")), updated.workspaces.map { it.labels })
        assertEquals(2, draft.agentCount(group))
        assertFalse(draft.copy(workspace = "herdr:other:core:terminals").canShare)
        assertFalse(draft.copy(workspace = "tmux:chats").canShare)
    }

    @Test
    fun filterMatchesEitherScopeByWholeNameIgnoringCase() {
        val personal = listOf("Ready for QA", "Web")
        assertTrue(space.matchesAgentLabel("ready FOR qa", personal))
        assertTrue(space.matchesAgentLabel("WIDGETS", null))
        assertTrue(space.matchesAgentLabel(null, null))
        assertFalse(space.matchesAgentLabel("QA", personal))
        assertFalse(space.matchesAgentLabel("Widget", personal))
        assertFalse(space.matchesAgentLabel("forecast", personal))
        assertFalse(space.copy(labels = emptyList()).matchesAgentLabel("Widgets", personal))
    }

    @Test
    fun printableUnicodeMatchesHostLimits() {
        assertEquals("In review", AgentLabels.clean(" In   review  "))
        assertNull(AgentLabels.clean("\t"))
        assertNull(AgentLabels.clean("test\nlabel"))
        assertEquals("😀".repeat(24), AgentLabels.clean("😀".repeat(24)))
        assertNull(AgentLabels.clean("😀".repeat(25)))
    }
}
