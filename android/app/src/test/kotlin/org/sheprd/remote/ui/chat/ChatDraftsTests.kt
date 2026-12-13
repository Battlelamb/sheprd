package org.sheprd.remote.ui.chat

import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test
import org.sheprd.model.PaneKey

class ChatDraftsTests {
    @Test
    fun contextSurvivesTextEditsAndIsPurgedOnlyForTheForgottenHost() {
        val first = PaneKey("studio", "p1")
        val other = PaneKey("mac", "p1")
        val item = org.sheprd.model.DraftContext("studio", "ws", "session",
            org.sheprd.model.DraftContext.Kind.TERMINAL, "Tests", "studio", text = "failed")
        ChatDrafts.update(first) { it.copy(context = listOf(item)) }
        ChatDrafts.update(other) { it.copy(context = listOf(item.copy(device = "mac"))) }
        var text by ChatDrafts.text(first)
        text = "explain"
        assertEquals(listOf(item), ChatDrafts[first].context)
        ChatDrafts.forgetContext("studio")
        assertEquals("explain", text)
        assertTrue(ChatDrafts[first].context.isEmpty())
        assertEquals(1, ChatDrafts[other].context.size)
        ChatDrafts.clear(first)
        ChatDrafts.clear(other)
    }

    @Test
    fun `a pane's draft outlives the screen that typed it`() {
        val key = PaneKey("mac", "draft-kept")
        var typed by ChatDrafts.text(key)
        typed = "half a message"
        val reopened by ChatDrafts.text(key)
        assertEquals("half a message", reopened)
        ChatDrafts.clear(key)
    }

    @Test
    fun `each pane has its own draft`() {
        val one = PaneKey("mac", "draft-one")
        val two = PaneKey("mac", "draft-two")
        ChatDrafts.update(one) { it.copy(text = "for one") }
        assertEquals("", ChatDrafts[two].text)
        assertEquals("for one", ChatDrafts[one].text)
        ChatDrafts.clear(one)
    }

    @Test
    fun `two screens of one pane share the draft, even after another pane opens`() {
        val key = PaneKey("mac", "draft-shared")
        var first by ChatDrafts.text(key)
        val second by ChatDrafts.text(key)
        // Opening and emptying another pane never detaches this pane's screens.
        ChatDrafts.update(PaneKey("mac", "draft-other")) { it }
        first = "typed in the first"
        assertEquals("typed in the first", second)
        ChatDrafts.clear(key)
    }

    @Test
    fun `an emptied draft is forgotten`() {
        val key = PaneKey("mac", "draft-emptied")
        ChatDrafts.update(key) { it.copy(text = "x") }
        ChatDrafts.update(key) { it.copy(text = "") }
        assertTrue(ChatDrafts[key].isEmpty)
    }
}
