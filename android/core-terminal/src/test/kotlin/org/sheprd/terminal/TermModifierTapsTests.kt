package org.sheprd.terminal

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test
import org.sheprd.terminal.TermInput.Modifiers
import org.sheprd.terminal.TermModifierTaps.Key

class TermModifierTapsTests {
    private val taps = TermModifierTaps()

    @Test
    fun aTapHoldsForOneKeyAndALaterTapReleases() {
        val held = taps.tap(Key.CTRL, Modifiers.NONE, now = 1_000)
        assertTrue(held.ctrl)
        assertFalse(held.ctrlLocked)
        assertEquals(Modifiers.NONE, held.afterKey)
        assertEquals(Modifiers.NONE, taps.tap(Key.CTRL, held, now = 1_351))
    }

    @Test
    fun aSecondTapInTimeLocksUntilTappedAgain() {
        val held = taps.tap(Key.ALT, Modifiers.NONE, now = 1_000)
        val locked = taps.tap(Key.ALT, held, now = 1_350)
        assertTrue(locked.altLocked)
        assertEquals(locked, locked.afterKey.afterKey)
        // Even at once: a third tap releases.
        assertEquals(Modifiers.NONE, taps.tap(Key.ALT, locked, now = 1_360))
    }

    @Test
    fun aKeyOrAnotherModifierBetweenTheTapsDoesNotLock() {
        val held = taps.tap(Key.CTRL, Modifiers.NONE, now = 0)
        val again = taps.tap(Key.CTRL, held.afterKey, now = 100)
        assertTrue(again.ctrl)
        assertFalse(again.ctrlLocked)
        val both = taps.tap(Key.ALT, again, now = 150)
        assertFalse(taps.tap(Key.CTRL, both, now = 200).ctrl)
    }

    @Test
    fun shiftLatchesAsBefore() {
        val on = taps.tap(Key.SHIFT, Modifiers.NONE, now = 0)
        assertTrue(on.afterKey.shift)
        assertEquals(Modifiers.NONE, taps.tap(Key.SHIFT, on, now = 10))
    }

    @Test
    fun aLockAppliesToEveryCharacterTypedAtOnce() {
        val locked = Modifiers(ctrl = true, ctrlLocked = true)
        assertEquals(listOf(TermInput.Send.Keys(listOf("ctrl+a", "ctrl+b"))), TermInput.sends("ab", locked))
        assertEquals(listOf(TermInput.Send.Keys(listOf("ctrl+a", "b"))), TermInput.sends("ab", Modifiers(ctrl = true)))
    }
}
