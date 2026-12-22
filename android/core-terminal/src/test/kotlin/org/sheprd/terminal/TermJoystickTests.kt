package org.sheprd.terminal

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import org.sheprd.terminal.TermJoystick.Direction

class TermJoystickTests {
    private val joystick = TermJoystick()

    @Test
    fun restsUntilTheFingerHasTravelled() {
        assertFalse(joystick.drag(8f, 3f))
        assertNull(joystick.waitMs(0))
        assertNull(joystick.take(0))
        assertTrue(joystick.drag(9f, 3f))
        assertEquals(Direction.RIGHT, joystick.take(0))
    }

    @Test
    fun theLargerAxisWins() {
        joystick.drag(-10f, 9f)
        assertEquals(Direction.LEFT, joystick.direction)
        joystick.drag(-10f, 20f)
        assertEquals(Direction.DOWN, joystick.direction)
        joystick.drag(3f, -20f)
        assertEquals(Direction.UP, joystick.direction)
    }

    @Test
    fun repeatsFasterFurtherOutButNeverPastTheLimit() {
        assertEquals(190L, TermJoystick.intervalMs(10f))
        assertEquals(70L, TermJoystick.intervalMs(50f))
        assertEquals(40L, TermJoystick.intervalMs(60f))
        assertEquals(40L, TermJoystick.intervalMs(500f))
        joystick.drag(10f, 0f)
        joystick.take(1_000)
        assertEquals(190L, joystick.waitMs(1_000))
        assertNull(joystick.take(1_189))
        // Pulling further shortens the pause already running.
        joystick.drag(60f, 0f)
        assertEquals(Direction.RIGHT, joystick.take(1_040))
    }

    @Test
    fun aNewDirectionAnswersAtOnceButIsStillBounded() {
        joystick.drag(10f, 0f)
        joystick.take(1_000)
        assertTrue(joystick.drag(0f, 12f))
        assertNull(joystick.take(1_039))
        assertEquals(Direction.DOWN, joystick.take(1_040))
        assertEquals(184L, joystick.waitMs(1_040))
    }

    @Test
    fun backNearTheStartPausesAndLettingGoStops() {
        joystick.drag(30f, 0f)
        joystick.take(0)
        assertFalse(joystick.drag(2f, 0f))
        assertNull(joystick.waitMs(5_000))
        assertTrue(joystick.drag(30f, 0f))
        assertEquals(Direction.RIGHT, joystick.take(5_000))
        joystick.release()
        assertNull(joystick.direction)
        assertNull(joystick.take(9_000))
    }
}
