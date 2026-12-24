package org.sheprd.model

import kotlinx.coroutines.runBlocking
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class ChatHistoryTest {
    private fun reply(id: Long) = Entry(id, EntryKind.Agent("Working"))
    private fun page(vararg entries: Entry) = ChatHistoryPage(entries.toList(), hasMore = true, trimmed = false)

    @Test fun oneTapStopsAtTheFirstPageWithANewPrompt() = runBlocking {
        val requests = mutableListOf<Long>()
        val loaded = ChatHistory().loadToPrompt(10) { before ->
            requests += before
            when (before) {
                10L -> page(reply(8), reply(9))
                8L -> page(reply(7))
                7L -> SheprdJson.decodeFromString<ChatHistoryPage>(
                    """{"entries":[{"id":5,"kind":{"type":"user","text":"Why?"}},
                       {"id":6,"kind":{"type":"agent","text":"Because"}}],"has_more":true,"trimmed":false}""",
                )
                else -> error("Unexpected request")
            }
        }
        assertEquals(listOf(10L, 8L, 7L), requests)
        assertEquals((5L..9L).toList(), loaded.entries.map { it.id })
        assertNull(loaded.failure)
        assertNull(loaded.end)
        val next = loaded.loadToPrompt(10) { page(reply(it - 1)).copy(hasMore = false) }
        assertEquals(ChatHistory.End.COMPLETE, next.end)
    }

    @Test fun failedOrInvalidPagePreservesTheRetryBoundary() = runBlocking {
        val partial = ChatHistory().loadToPrompt(4) { if (it == 4L) page(reply(3)) else error("offline") }
        assertEquals("offline", partial.failure)
        for (invalid in listOf(page(), page(reply(3)), page(reply(2), reply(1)))) {
            val retry = partial.loadToPrompt(4) { invalid }
            assertTrue(retry.failure != null)
            assertEquals(listOf(reply(3)), retry.entries)
        }
        val loaded = partial.loadToPrompt(4) {
            assertEquals(3L, it)
            ChatHistoryPage(listOf(reply(2)), hasMore = false, trimmed = true)
        }
        assertNull(loaded.failure)
        assertEquals(ChatHistory.End.TRIMMED, loaded.end)
    }

    @Test fun slidingWindowKeepsTheJoinAndDropsDisjointHistory() {
        val loaded = ChatHistory(entries = listOf(reply(1), reply(2)))
        val moved = requireNotNull(loaded.aligned(listOf(reply(3), reply(4)), 4))
        assertEquals(listOf(reply(1), reply(2), reply(3)), moved.entries)
        assertEquals(loaded, moved.aligned(listOf(reply(4)), 3))
        assertNull(moved.aligned(listOf(reply(4)), 10))
    }

    @Test fun endlessRepliesStopAtThePageBudget() = runBlocking {
        val loaded = ChatHistory().loadToPrompt(100) { page(reply(it - 1)) }
        assertEquals(ChatHistory.End.LIMIT, loaded.end)
        assertEquals(32, loaded.entries.size)
    }

    @Test fun filterScansPastReplyBudgetAndResumesAfterFailure() = runBlocking {
        var history = ChatHistory()
        repeat(32) {
            history = history.loadPage(100) { page(Entry(it - 1, EntryKind.User("prompt"))) }
        }
        assertEquals(ChatHistory.End.LIMIT, history.end)
        assertNull(history.endFor(true))
        history = history.loadPage(100) { page(reply(67)) }
        history = history.loadPage(100) { error("offline") }
        assertEquals("offline", history.failure)
        history = history.loadPage(100) {
            assertEquals(67L, it)
            page(Entry(5, EntryKind.User("older")), reply(6))
        }
        assertNull(history.failure)
        history = history.loadPage(100) {
            assertEquals(5L, it)
            page(Entry(1, EntryKind.User("first")), reply(2)).copy(hasMore = false)
        }
        assertEquals(ChatHistory.End.COMPLETE, history.endFor(true))
        assertEquals(ChatHistory.End.LIMIT, history.endFor(false))
        assertEquals(listOf(1L, 5L), history.olderPrompts.map { it.id })
        assertEquals(68L, history.entries.first().id)
        assertNull(history.aligned(listOf(reply(100)), 150))
    }

    @Test fun streamingKeepsTheOldestPromptAndScanCursorAtCapacity() = runBlocking {
        var history = ChatHistory()
        repeat(32) {
            history = history.loadPage(3301) { before ->
                ChatHistoryPage((before - 100 until before).map { Entry(it, EntryKind.User("prompt")) }, true, false)
            }
        }
        val moved = requireNotNull(history.aligned(listOf(reply(3301), reply(3302)), 3302))
        val loaded = moved.loadPage(3302) {
            assertEquals(101L, it)
            page(Entry(1, EntryKind.User("first"))).copy(hasMore = false)
        }
        assertEquals(listOf(1L, 101L), loaded.olderPrompts.map { it.id })
        assertEquals(102L, loaded.entries.first().id)
        assertEquals(3301L, loaded.entries.last().id)
        assertEquals(ChatHistory.End.COMPLETE, loaded.endFor(true))
    }
}
