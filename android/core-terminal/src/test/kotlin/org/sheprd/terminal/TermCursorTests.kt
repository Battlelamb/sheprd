package org.sheprd.terminal

import org.junit.Assert.assertEquals
import org.junit.Test

class TermCursorTests {
    private val home = TermCursor.HOME

    @Test
    fun gboardsAbsoluteMovesBecomeSteps() {
        // What Gboard 14.2 sent for a swipe left, then right, after typing one character.
        val cursor = TermCursor()
        cursor.committed("a")
        val moves = listOf(home, home - 2, home - 4, home - 5, home - 3).map { cursor.move(it, it, composing = false) }
        assertEquals(listOf(-1, -2, -2, -1, 2), moves)
    }

    @Test
    fun settingTheCursorWhereItIsMovesNothing() {
        val cursor = TermCursor()
        cursor.committed("ab")
        cursor.deleted()
        assertEquals(0, cursor.move(home + 1, home + 1, composing = false))
    }

    @Test
    fun rangesAndCompositionsAreNotMoves() {
        val cursor = TermCursor()
        assertEquals(0, cursor.move(home - 3, home, composing = false))
        assertEquals(0, cursor.move(home - 3, home - 3, composing = true))
        assertEquals(0, cursor.move(-1, -1, composing = false))
        assertEquals(home, cursor.position)
    }

    @Test
    fun oneMoveIsBounded() {
        val cursor = TermCursor()
        assertEquals(-TermCursor.MAX_STEPS, cursor.move(home - 5_000, home - 5_000, composing = false))
        assertEquals(TermCursor.MAX_STEPS, cursor.move(Int.MAX_VALUE, Int.MAX_VALUE, composing = false))
    }

    @Test
    fun theCursorComesHomeBeforeItRunsOutOfRoom() {
        val cursor = TermCursor()
        repeat(home - TermCursor.ROOM) { cursor.deleted() }
        assertEquals(TermCursor.ROOM, cursor.position)
        cursor.deleted()
        assertEquals(home, cursor.position)
    }

    @Test
    fun theClaimedTextIsBlankAroundTheComposition() {
        val cursor = TermCursor()
        assertEquals("  かな", cursor.before(4, "かな"))
        assertEquals("な", cursor.before(1, "かな"))
        assertEquals("   ", cursor.after(3))
        assertEquals("", cursor.before(-1, ""))
        assertEquals(TermCursor.ROOM, cursor.after(10_000).length)
    }

    @Test
    fun gboardsBackspaceSwipeDeletesNoBlanks() {
        // What Gboard sent: the blank run selected, the cursor put back, then the run deleted.
        val cursor = TermCursor()
        cursor.committed("ab")
        assertEquals(0, cursor.move(home + 2 - TermCursor.ROOM, home + 2, composing = false))
        assertEquals(0, cursor.move(home + 2, home + 2, composing = false))
        assertEquals(0, cursor.backspaces(TermCursor.ROOM))
        // The next backspace is an ordinary one.
        assertEquals(1, cursor.backspaces(1))
    }

    @Test
    fun aKeyboardDeletesInBulkOnlyWhatItTyped() {
        val cursor = TermCursor()
        assertEquals(1, cursor.backspaces(1))
        assertEquals(1, cursor.backspaces(48))
        // Replacing the word it just typed.
        cursor.committed("teh")
        assertEquals(3, cursor.backspaces(3))
        repeat(3) { cursor.deleted() }
        assertEquals(1, cursor.backspaces(3))
        // Long typing never makes the whole blank run its own.
        repeat(300) { cursor.committed("x") }
        assertEquals(1, cursor.backspaces(TermCursor.ROOM))
        assertEquals(0, cursor.backspaces(0))
    }
}
