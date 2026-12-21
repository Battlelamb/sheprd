package org.sheprd.remote.ui.terminal

import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Job
import kotlinx.coroutines.cancel
import kotlinx.coroutines.test.StandardTestDispatcher
import kotlinx.coroutines.test.TestScope
import kotlinx.coroutines.test.advanceUntilIdle
import kotlinx.coroutines.test.runTest
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNotSame
import org.junit.Assert.assertNull
import org.junit.Assert.assertSame
import org.junit.Test
import org.sheprd.model.PaneKey
import org.sheprd.terminal.TermInput

class TermTypingTests {
    private val sent = mutableListOf<TermInput.Send>()
    private var gate = CompletableDeferred<String?>()

    private fun TestScope.typing() = TermTyping(
        send = { send ->
            sent += send
            gate.await().also { gate = CompletableDeferred() }
        },
        scope = CoroutineScope(StandardTestDispatcher(testScheduler)),
        now = { testScheduler.currentTime },
    )

    @Test
    fun leavingTheScreenStillSendsWhatWasTyped() = runTest {
        val typing = typing()
        val screen = CoroutineScope(Job())
        typing.type("a")
        advanceUntilIdle()
        typing.press("enter")
        typing.paste("ls")
        // The person leaves while the first request is out.
        screen.cancel()
        gate.complete(null)
        advanceUntilIdle()
        gate.complete(null)
        advanceUntilIdle()
        gate.complete(null)
        advanceUntilIdle()

        assertEquals(TermInput.sends("a").first(), sent.first())
        assertEquals(3, sent.size)
        assertEquals(TermInput.Send.Paste("ls"), sent.last())
        assertNull(typing.problem)
    }

    @Test
    fun aFailedRequestDropsWhatWasQueuedBehindIt() = runTest {
        val typing = typing()
        var pasted: Boolean? = null
        typing.type("a")
        advanceUntilIdle()
        typing.paste("ls") { pasted = it }
        gate.complete("offline")
        advanceUntilIdle()

        assertEquals(1, sent.size)
        assertEquals("offline", typing.problem)
        assertEquals(false, pasted)
    }

    @Test
    fun reopeningAPaneQueuesBehindWhatAnEarlierScreenIsStillSending() = runTest {
        val key = PaneKey("mac", "reopen")
        val first = TermTyping.forPane(key) { typing() }
        first.type("a")
        advanceUntilIdle()
        first.press("enter")

        // The pane opens again while "a" is out: its typing is the same, so new keys wait behind Enter.
        val second = TermTyping.forPane(key) { typing() }
        assertSame(first, second)
        second.type("b")
        repeat(3) {
            gate.complete(null)
            advanceUntilIdle()
        }
        assertEquals(listOf("a", "enter", "b"), sent.flatMap { (it as TermInput.Send.Keys).keys })

        // Once everything is sent, opening the pane starts afresh.
        assertNotSame(first, TermTyping.forPane(key) { typing() })
    }
}
