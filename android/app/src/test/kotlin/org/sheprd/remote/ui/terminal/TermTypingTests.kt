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
import org.junit.Assert.assertNull
import org.junit.Test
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
}
