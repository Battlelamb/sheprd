package org.sheprd.terminal

import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import org.sheprd.terminal.TermInput.Send

class TermSendQueueTests {
    private fun keys(vararg k: String) = Send.Keys(k.toList())

    @Test
    fun adjacentKeysBatchUpToTheDaemonsLimit() {
        val queue = TermSendQueue()
        repeat(70) { queue.enqueue(listOf(keys("a")), now = 0) }
        assertEquals(listOf(64, 6), queue.queued.map { (it.send as Send.Keys).keys.size })
    }

    @Test
    fun keysTypedWhileARequestIsInFlightGoInTheNextOneInOrder() {
        val queue = TermSendQueue()
        queue.enqueue(listOf(keys("a")), now = 0)
        val first = queue.popNext(now = 0)!!
        queue.enqueue(listOf(keys("b")), now = 1)
        queue.enqueue(listOf(keys("c")), now = 2)
        assertEquals(keys("a"), first.send)
        assertEquals(keys("b", "c"), queue.popNext(now = 0)!!.send)
        assertNull(queue.popNext(now = 2))
    }

    @Test
    fun backspaceCancelsAnUnsentCharacterLocally() {
        val queue = TermSendQueue()
        queue.enqueue(listOf(keys("a", "b")), now = 0)
        queue.enqueue(listOf(keys("backspace")), now = 1)
        assertEquals(listOf(keys("a")), queue.queued.map { it.send })
        assertEquals("a", queue.echo.text)
        queue.enqueue(listOf(keys("backspace")), now = 2)
        assertTrue(queue.isEmpty)
        assertEquals("", queue.echo.text)
    }

    @Test
    fun backspaceAfterASentCharacterIsSent() {
        val queue = TermSendQueue()
        queue.enqueue(listOf(keys("a")), now = 0)
        queue.popNext(now = 0)
        queue.enqueue(listOf(keys("backspace")), now = 1)
        assertEquals(keys("backspace"), queue.popNext(now = 0)!!.send)
        // Nor does it cancel a chord or a paste.
        queue.enqueue(listOf(keys("ctrl+c")), now = 2)
        queue.enqueue(listOf(keys("backspace")), now = 3)
        assertEquals(keys("ctrl+c", "backspace"), queue.popNext(now = 0)!!.send)
        queue.enqueue(listOf(Send.Paste("hi")), now = 4)
        queue.enqueue(listOf(keys("backspace")), now = 5)
        assertEquals(2, queue.queued.size)
    }

    @Test
    fun aFailureDropsWhatFollowedAndReturnsTheirTags() {
        val queue = TermSendQueue()
        queue.enqueue(listOf(keys("a")), now = 0)
        queue.enqueue(listOf(Send.Paste("one"), Send.Paste("two")), now = 0, tag = 7)
        queue.popNext(now = 0)
        assertEquals(listOf(7), queue.failAll())
        assertTrue(queue.isEmpty)
        assertEquals("", queue.echo.text)
    }

    @Test
    fun echoShowsTypingAndClearsOnlyOnceTakenAndQuiet() {
        val queue = TermSendQueue()
        queue.enqueue(listOf(keys("l", "s", "enter")), now = 0)
        assertEquals("ls⏎", queue.echo.text)
        queue.popNext(now = 0)
        queue.settle(now = 5_000)
        assertEquals("ls⏎", queue.echo.text)
        queue.delivered(now = 100)
        queue.settle(now = 1_000)
        assertEquals("ls⏎", queue.echo.text)
        queue.settle(now = TermEcho.QUIET_MS)
        assertEquals("", queue.echo.text)
    }
}
