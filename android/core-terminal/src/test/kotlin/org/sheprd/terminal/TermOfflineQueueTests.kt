package org.sheprd.terminal

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import org.sheprd.terminal.TermInput.Send

class TermOfflineQueueTests {
    private val expiry = TermSendQueue.EXPIRY_MS

    private fun keys(vararg k: String) = Send.Keys(k.toList())

    private fun offline() = TermSendQueue().apply { relink(TermLink.DOWN) }

    @Test
    fun waitingInputGoesByItselfUpToThirtySeconds() {
        val queue = offline()
        queue.enqueue(listOf(keys("a")), now = 0)
        assertTrue(queue.waiting)
        assertNull(queue.popNext(now = 1))
        assertEquals(expiry, queue.expiresAt)
        queue.relink(TermLink.UP)
        assertEquals(keys("a"), queue.popNext(now = expiry)?.send)
    }

    @Test
    fun theOldestInputDecidesTheExpiry() {
        val queue = offline()
        queue.enqueue(listOf(keys("a")), now = 0)
        queue.enqueue(listOf(keys("b")), now = expiry)
        queue.relink(TermLink.UP)
        assertNull(queue.popNext(now = expiry + 1))
        assertTrue(queue.held)
        assertNull(queue.expiresAt)
    }

    @Test
    fun heldInputGoesOnlyWhenReleasedWhileConnected() {
        val queue = offline()
        queue.enqueue(listOf(keys("a")), now = 0)
        queue.expire(now = expiry + 1)
        queue.release(now = expiry + 1)
        assertTrue("nothing to send it over", queue.held)
        queue.relink(TermLink.UP)
        assertNull(queue.popNext(now = expiry + 2))
        queue.release(now = expiry + 3)
        assertEquals("typed afresh", expiry + 3, queue.queued.first().at)
        assertEquals(keys("a"), queue.popNext(now = expiry + 3)?.send)
    }

    @Test
    fun aConnectionWithoutTheTerminalSendsNothing() {
        val queue = offline()
        queue.enqueue(listOf(keys("a")), now = 0)
        queue.relink(TermLink.SYNCING)
        queue.enqueue(listOf(keys("b")), now = 1)
        assertNull(queue.popNext(now = 2))
        queue.expire(now = expiry + 1)
        queue.release(now = expiry + 1)
        assertTrue("not even for the person", queue.held)
        queue.relink(TermLink.UP)
        queue.release(now = expiry + 2)
        assertEquals(keys("a", "b"), queue.popNext(now = expiry + 3)?.send)
    }

    @Test
    fun aRequestWhoseInputWasDroppedNeverWaitsAgain() {
        for (drop in listOf<(TermSendQueue) -> Unit>({ it.failAll() }, { it.dropWaiting() })) {
            val queue = TermSendQueue()
            queue.enqueue(listOf(keys("a")), now = 0)
            val out = queue.popNext(now = 0)!!
            queue.relink(TermLink.DOWN)
            drop(queue)
            assertFalse(queue.unsent(out))
            assertTrue(queue.isEmpty)
            assertEquals("", queue.echo.text)
        }
    }

    @Test
    fun aLostRequestLeavesOnlyWhatFollowedIt() {
        val queue = TermSendQueue()
        queue.enqueue(listOf(keys("a")), now = 0)
        queue.popNext(now = 0)
        queue.enqueue(listOf(keys("b")), now = 1)
        queue.lost()
        assertEquals(TermSendQueue.Hold.UNSURE, queue.hold)
        assertEquals("b", queue.echo.text)
        assertEquals(listOf(keys("b")), queue.queued.map { it.send })

        // With nothing behind it there is nothing to decide.
        val alone = TermSendQueue()
        alone.enqueue(listOf(keys("a")), now = 0)
        alone.popNext(now = 0)
        alone.lost()
        assertFalse(alone.held)
        assertFalse(alone.waiting)
    }

    @Test
    fun anUnsentRequestWaitsFirstAndNewInputTriesAgain() {
        val queue = TermSendQueue()
        queue.enqueue(listOf(keys("a")), now = 0)
        queue.unsent(queue.popNext(now = 0)!!)
        assertTrue(queue.waiting)
        assertNull(queue.popNext(now = 1))
        assertEquals("a", queue.echo.text)
        queue.enqueue(listOf(keys("b")), now = 2)
        assertEquals(keys("a", "b"), queue.popNext(now = 3)?.send)
    }

    @Test
    fun anAnswerThatTookTooLongHoldsTheRest() {
        val queue = TermSendQueue()
        queue.enqueue(listOf(keys("a")), now = 0)
        queue.popNext(now = 0)
        queue.enqueue(listOf(keys("enter")), now = 1)
        // The phone slept in between.
        queue.delivered(now = expiry + 1)
        assertTrue(queue.held)
    }

    @Test
    fun waitingInputIsBoundedButStillEditable() {
        val queue = offline()
        val fill = Send.Paste("é".repeat(TermSendQueue.MAX_WAITING / 2 - 1))
        assertTrue(queue.accepts(listOf(fill)))
        queue.enqueue(listOf(fill), now = 0)
        queue.enqueue(listOf(keys("a", "b")), now = 0)
        assertFalse(queue.accepts(listOf(keys("c"))))
        assertTrue(queue.accepts(listOf(keys("backspace"))))
        queue.enqueue(listOf(keys("backspace")), now = 1)
        assertTrue(queue.accepts(listOf(keys("c"))))
        // Online, nothing is refused.
        assertTrue(TermSendQueue().accepts(listOf(Send.Paste("x".repeat(100_000)))))
    }

    @Test
    fun anEndedTerminalDropsWhatWaitsAndNamesIt() {
        val queue = offline()
        queue.enqueue(listOf(Send.Paste("x")), now = 0, tag = 3)
        assertEquals(listOf(3), queue.relink(TermLink.ENDED))
        assertTrue(queue.isEmpty)
        assertEquals("", queue.echo.text)
    }

    @Test
    fun takingBackTheLastHeldCharacterEndsTheHold() {
        val queue = offline()
        queue.enqueue(listOf(keys("a")), now = 0)
        queue.expire(now = expiry + 1)
        queue.enqueue(listOf(keys("backspace")), now = expiry + 2)
        assertFalse(queue.held)
        assertFalse(queue.waiting)
    }

    @Test
    fun theLinkIsUpOnlyOnceTheTerminalShows() {
        fun link(paired: Boolean = true, online: Boolean = true, shown: Boolean = true, refused: Boolean = false) =
            TermLink.of(paired, online, shown, refused)
        assertEquals(TermLink.UP, link())
        assertEquals(TermLink.SYNCING, link(shown = false))
        assertEquals(TermLink.DOWN, link(online = false, shown = false))
        assertEquals(TermLink.ENDED, link(paired = false, online = false))
        assertEquals(TermLink.ENDED, link(refused = true))
    }
}
