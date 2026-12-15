package org.sheprd.remote.ui.chat

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import org.sheprd.model.Entry
import org.sheprd.model.EntryKind
import org.sheprd.model.MarkdownBlock

/** A chat named after its latest prompt is told apart from one with its own name. */
class ChatTitleTests {
    private val prompt = "The top iOS now shows similar text,\nis this because we rename tabs automatically now?"

    @Test
    fun `a title cut from the prompt repeats it`() {
        assertTrue(ChatTitle.repeats("The top iOS now shows similar text, is…", prompt))
        assertTrue(ChatTitle.repeats("The top iOS now shows simi…", prompt))
    }

    @Test
    fun `a whole short prompt repeats it`() {
        assertTrue(ChatTitle.repeats("Fix the build", "  Fix the\tbuild "))
    }

    @Test
    fun `a title of its own does not repeat it`() {
        assertFalse(ChatTitle.repeats("iOS title ribbon", prompt))
        assertFalse(ChatTitle.repeats("", prompt))
        assertFalse(ChatTitle.repeats("…", prompt))
    }

    @Test
    fun `the latest prompt is the last one the person sent`() {
        val entries = listOf(
            Entry(1, EntryKind.User("Fix the build")),
            Entry(2, EntryKind.Agent("Fixed.")),
            Entry(3, EntryKind.User(prompt)),
            Entry(4, EntryKind.Agent("Looking.")),
        )
        assertEquals(prompt, ChatTitle.latestPrompt(entries))
        assertNull(ChatTitle.latestPrompt(listOf(Entry(1, EntryKind.Agent("Hello.")))))
    }

    @Test
    fun `oneLine collapses line breaks and extra spaces`() {
        assertEquals("First line second line third", ChatTitle.oneLine("  First line\n\nsecond\tline   third  "))
    }

    @Test
    fun `stickyPrompt tracks whichever turn response is scrolled into view`() {
        val items = listOf(
            ChatListItem.NoticeRow("n0", "Session started"),
            ChatListItem.Prompt(1L, "First prompt"),
            ChatListItem.MarkdownRow("m1a", MarkdownBlock.Paragraph("Response one, part A"), entry = 2L),
            ChatListItem.MarkdownRow("m1b", MarkdownBlock.Paragraph("Response one, part B"), entry = 2L),
            ChatListItem.Prompt(3L, "Second prompt"),
            ChatListItem.Prompt(4L, "Steering prompt"),
            ChatListItem.MarkdownRow("m2a", MarkdownBlock.Paragraph("Response two"), entry = 5L),
        )
        assertNull(ChatTitle.stickyPrompt(emptyList(), 0))
        // Before the first prompt or while a prompt itself is at the top, nothing sticks.
        assertNull(ChatTitle.stickyPrompt(items, 0))
        assertNull(ChatTitle.stickyPrompt(items, 1))
        // Inside turn 1's response, turn 1's prompt sticks.
        assertEquals(StickyPrompt(1, "First prompt"), ChatTitle.stickyPrompt(items, 2))
        assertEquals(StickyPrompt(1, "First prompt"), ChatTitle.stickyPrompt(items, 3))
        // Once turn 2's prompt reaches the top, turn 1's prompt clears immediately.
        assertNull(ChatTitle.stickyPrompt(items, 4))
        // Back-to-back prompts never stick the earlier prompt above the visible one.
        assertNull(ChatTitle.stickyPrompt(items, 5))
        // Inside turn 2's response (and past flatItems into footer/queued rows), steering prompt sticks.
        assertEquals(StickyPrompt(5, "Steering prompt"), ChatTitle.stickyPrompt(items, 6))
        assertEquals(StickyPrompt(5, "Steering prompt"), ChatTitle.stickyPrompt(items, 8))
    }
}
