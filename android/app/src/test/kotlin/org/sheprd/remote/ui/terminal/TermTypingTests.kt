package org.sheprd.remote.ui.terminal

import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Job
import kotlinx.coroutines.cancel
import kotlinx.coroutines.test.StandardTestDispatcher
import kotlinx.coroutines.test.TestScope
import kotlinx.coroutines.test.advanceTimeBy
import kotlinx.coroutines.test.advanceUntilIdle
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotSame
import org.junit.Assert.assertNull
import org.junit.Assert.assertSame
import org.junit.Assert.assertTrue
import org.junit.Test
import org.sheprd.model.PaneKey
import org.sheprd.terminal.TermInput
import org.sheprd.terminal.TermJoystick
import org.sheprd.terminal.TermLink
import org.sheprd.terminal.TermModifierTaps
import org.sheprd.terminal.TermSendQueue
import org.sheprd.terminal.TermSent

class TermTypingTests {
    private val sent = mutableListOf<TermInput.Send>()
    private var stillCurrent: () -> Boolean = { true }
    private var gate = CompletableDeferred<TermSent>()

    private fun TestScope.typing() = TermTyping(
        send = { send, current ->
            sent += send
            stillCurrent = current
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
        gate.complete(TermSent.Delivered)
        advanceUntilIdle()
        gate.complete(TermSent.Delivered)
        advanceUntilIdle()
        gate.complete(TermSent.Delivered)
        advanceUntilIdle()

        assertEquals(TermInput.sends("a").first(), sent.first())
        assertEquals(3, sent.size)
        assertEquals(TermInput.Send.Paste("ls"), sent.last())
        assertNull(typing.problem)
    }

    @Test
    fun aRefusedRequestDropsWhatWasQueuedBehindIt() = runTest {
        val typing = typing()
        var pasted: Boolean? = null
        typing.type("a")
        advanceUntilIdle()
        typing.paste("ls") { pasted = it }
        gate.complete(TermSent.Refused("closed"))
        advanceUntilIdle()

        assertEquals(1, sent.size)
        assertEquals("closed", typing.problem)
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
            gate.complete(TermSent.Delivered)
            advanceUntilIdle()
        }
        assertEquals(listOf("a", "enter", "b"), sent.flatMap { (it as TermInput.Send.Keys).keys })

        // Once everything is sent, opening the pane starts afresh.
        assertNotSame(first, TermTyping.forPane(key) { typing() })
    }

    private fun sentKeys() = sent.flatMap { (it as TermInput.Send.Keys).keys }

    @Test
    fun offlineTypingGoesInOrderOnceTheTerminalIsBack() = runTest {
        val typing = typing()
        typing.relink(TermLink.DOWN)
        typing.type("ls")
        typing.press("enter")
        advanceTimeBy(10_000)
        assertTrue(typing.waiting)
        assertEquals("ls⏎", typing.echo)

        // Connected, but this terminal has not shown yet: it may have closed meanwhile.
        typing.relink(TermLink.SYNCING)
        runCurrent()
        assertTrue(sent.isEmpty())
        typing.relink(TermLink.UP)
        runCurrent()
        assertEquals(listOf("l", "s", "enter"), sentKeys())
        assertFalse(typing.waiting)
    }

    @Test
    fun staleTypingWaitsForThePerson() = runTest {
        val typing = typing()
        typing.relink(TermLink.DOWN)
        typing.type("rm")
        advanceTimeBy(TermSendQueue.EXPIRY_MS + 10)
        assertTrue(typing.hold != null)
        assertFalse(typing.ready)
        typing.relink(TermLink.UP)
        typing.type("x")
        runCurrent()
        assertTrue(sent.isEmpty())

        typing.sendHeld()
        runCurrent()
        assertEquals(listOf("r", "m", "x"), sentKeys())
        assertNull(typing.hold)
    }

    @Test
    fun aLostRequestIsNeverSentAgainAndHoldsWhatFollows() = runTest {
        val typing = typing()
        var written: Boolean? = null
        typing.paste("first") { written = it }
        runCurrent()
        typing.type("b")
        gate.complete(TermSent.Unknown("timeout"))
        runCurrent()
        assertEquals("timeout", typing.problem)
        assertEquals(false, written)
        assertTrue(typing.hold != null)
        assertEquals("b", typing.echo)
        assertEquals(1, sent.size)

        typing.discard()
        assertFalse(typing.waiting)
        assertNull(typing.problem)
        typing.type("c")
        runCurrent()
        assertEquals(listOf(TermInput.Send.Paste("first"), TermInput.Send.Keys(listOf("c"))), sent)
    }

    @Test
    fun aRequestThatNeverLeftGoesAgainBeforeTheRest() = runTest {
        val typing = typing()
        typing.type("a")
        runCurrent()
        typing.relink(TermLink.DOWN)
        typing.type("b")
        gate.complete(TermSent.NotSent("unreachable"))
        runCurrent()
        assertEquals("ab", typing.echo)
        assertNull(typing.problem)
        typing.relink(TermLink.UP)
        repeat(2) {
            runCurrent()
            gate.complete(TermSent.Delivered)
        }
        runCurrent()
        assertEquals(listOf("a", "a", "b"), sentKeys())
    }

    @Test
    fun leavingDiscardsWhatWaits() = runTest {
        val typing = typing()
        var written: Boolean? = null
        typing.relink(TermLink.DOWN)
        typing.paste("ls") { written = it }
        typing.leave()
        assertEquals(false, written)
        assertFalse(typing.busy)
        typing.relink(TermLink.UP)
        advanceUntilIdle()
        assertTrue(sent.isEmpty())
    }

    @Test
    fun afterLeavingAFailureHoldsNothing() = runTest {
        for (failed in listOf(TermSent.Unknown("timeout"), TermSent.NotSent("unreachable"))) {
            val typing = typing()
            typing.type("a")
            runCurrent()
            typing.press("enter")
            typing.leave()
            gate.complete(failed)
            runCurrent()
            assertFalse(typing.busy)
        }
        assertEquals(listOf("a", "a"), sentKeys())
    }

    @Test
    fun aClosedTerminalDiscardsWhatWaits() = runTest {
        val typing = typing()
        typing.relink(TermLink.DOWN)
        typing.type("y")
        typing.relink(TermLink.ENDED)
        advanceUntilIdle()
        assertFalse(typing.busy)
        assertTrue(sent.isEmpty())
    }

    @Test
    fun tooMuchWaitingInputIsRefused() = runTest {
        val typing = typing()
        var written: Boolean? = null
        typing.relink(TermLink.DOWN)
        typing.type("a")
        typing.paste("x".repeat(TermSendQueue.MAX_WAITING)) { written = it }
        assertEquals(false, written)
        assertTrue(typing.problem != null)
        assertEquals("a", typing.echo)
    }

    @Test
    fun whatWaitedForAProgramThatEndedIsNotSent() = runTest {
        val typing = typing()
        typing.relink(TermLink.DOWN)
        typing.type("y")
        typing.programEnded()
        typing.relink(TermLink.UP)
        runCurrent()
        assertTrue(sent.isEmpty())
        assertTrue(typing.problem != null)

        // Online typing is not for one program: exiting to the shell keeps it.
        typing.type("l")
        typing.programEnded()
        runCurrent()
        assertEquals(listOf("l"), sentKeys())
    }

    @Test
    fun cursorMovesAreBoundedAndKeepAHeldModifier() = runTest {
        val typing = typing()
        typing.tap(TermModifierTaps.Key.CTRL)
        typing.move(-3)
        typing.move(0)
        assertTrue(typing.modifiers.ctrl)
        runCurrent()
        assertEquals(listOf("left", "left", "left"), sentKeys())
        // The first request is still out: a long swipe fills one more.
        typing.move(50)
        typing.move(50)
        gate.complete(TermSent.Delivered)
        runCurrent()
        assertEquals(List(TermInput.MAX_KEYS) { "right" }, (sent.last() as TermInput.Send.Keys).keys)
    }

    @Test
    fun aRequestOutWhenTheProgramEndedNeitherLeavesNorReturns() = runTest {
        val typing = typing()
        var written: Boolean? = null
        typing.paste("a") { written = it }
        runCurrent()
        assertTrue(stillCurrent())
        typing.relink(TermLink.DOWN)
        assertFalse(stillCurrent())
        typing.type("b")
        typing.programEnded()
        typing.relink(TermLink.UP)
        gate.complete(TermSent.NotSent("unreachable"))
        runCurrent()
        assertEquals(false, written)
        assertFalse(typing.busy)
        typing.type("c")
        runCurrent()
        assertEquals(listOf(TermInput.Send.Paste("a"), TermInput.Send.Keys(listOf("c"))), sent)
    }

    @Test
    fun heldInputCannotBeSentBeforeTheTerminalShows() = runTest {
        val typing = typing()
        typing.relink(TermLink.DOWN)
        typing.type("a")
        advanceTimeBy(TermSendQueue.EXPIRY_MS + 10)
        typing.relink(TermLink.SYNCING)
        assertFalse(typing.ready)
        typing.sendHeld()
        runCurrent()
        assertTrue(sent.isEmpty())
        assertTrue(typing.hold != null)
    }

    @Test
    fun waitingInputKeepsWhatItKnowsOfItsProgramAcrossScreens() = runTest {
        val key = PaneKey("mac", "rotate")
        val first = TermTyping.forPane(key) { typing() }
        first.relink(TermLink.DOWN)
        first.type("a")
        val second = TermTyping.forPane(key) { typing() }
        assertSame(first.program, second.program)
        second.leave()
    }

    @Test
    fun onlineTypingGoesOnWhenAProgramEnds() = runTest {
        val typing = typing()
        typing.type("a")
        runCurrent()
        typing.type("b")
        typing.programEnded()
        assertTrue(stillCurrent())
        // Even when that request has to be tried again, no key of the line is lost.
        gate.complete(TermSent.NotSent("unreachable"))
        runCurrent()
        assertEquals("ab", typing.echo)
        typing.type("c")
        repeat(2) {
            runCurrent()
            gate.complete(TermSent.Delivered)
        }
        runCurrent()
        assertEquals(listOf("a", "a", "b", "c"), sentKeys())
        assertNull(typing.problem)
    }

    @Test
    fun aRequestThatWaitedIsStoppedWhenItsProgramEnded() = runTest {
        val typing = typing()
        typing.relink(TermLink.DOWN)
        typing.type("a")
        typing.relink(TermLink.UP)
        runCurrent()
        assertTrue(stillCurrent())
        typing.programEnded()
        assertFalse(stillCurrent())
        gate.complete(TermSent.NotSent("stopped"))
        runCurrent()
        assertFalse(typing.busy)
    }

    @Test
    fun aLockedModifierLastsUntilTheTerminalIsLeft() = runTest {
        val typing = typing()
        typing.tap(TermModifierTaps.Key.CTRL)
        typing.tap(TermModifierTaps.Key.CTRL)
        typing.type("a")
        typing.type("b")
        typing.press("up")
        gate.complete(TermSent.Delivered)
        advanceUntilIdle()
        assertEquals(listOf("ctrl+a", "ctrl+b", "ctrl+up"), sent.flatMap { (it as TermInput.Send.Keys).keys })
        assertTrue(typing.modifiers.ctrlLocked)
        typing.leave()
        assertEquals(TermInput.Modifiers.NONE, typing.modifiers)
    }

    @Test
    fun theJoystickStopsWhileTooManyArrowsAreUnsent() = runTest {
        val typing = typing()
        typing.relink(TermLink.DOWN)
        repeat(200) { typing.steer(TermJoystick.Direction.LEFT) }
        typing.relink(TermLink.UP)
        repeat(4) {
            gate.complete(TermSent.Delivered)
            advanceTimeBy(1)
        }
        advanceUntilIdle()
        // Those pending when it stopped, and the one that passed the limit.
        assertEquals(TermInput.MAX_KEYS + 1, sent.sumOf { (it as TermInput.Send.Keys).keys.size })
        assertNull(typing.problem)
    }
}
