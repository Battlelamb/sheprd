package org.sheprd.terminal

import kotlin.math.abs

/**
 * Where the input method believes its cursor is. Gboard moves the cursor on
 * a spacebar swipe with absolute `setSelection` calls, kept within the text
 * the editor claims to have. The terminal's text is not the phone's to edit,
 * so the editor claims blank room on both sides of a cursor that starts at
 * [HOME], and each move becomes arrow keys. Positions are in UTF-16 units.
 */
class TermCursor {
    /** Where committed text ends; composing text follows it. */
    var position: Int = HOME
        private set

    /** How much of what stands before the cursor the input method typed itself; the rest is claimed blanks. */
    private var typed = 0

    /** The length of the range last selected, until something is typed or deleted. */
    private var selected = 0

    /** [text] was committed. */
    fun committed(text: String) {
        typed = if (text.endsWith('\n')) 0 else (typed + text.length).coerceAtMost(TermInput.MAX_KEYS)
        selected = 0
        place(position + text.length)
    }

    /** One character before the cursor went. */
    fun deleted() {
        typed = (typed - 1).coerceAtLeast(0)
        selected = 0
        place(position - 1)
    }

    /**
     * `deleteSurroundingText`: how many backspaces delete [length] units.
     * The claimed blanks look like one long word, which a keyboard deletes
     * whole: a range it selected first (Gboard's swipe on backspace) deletes
     * nothing, as no such text exists, and otherwise a deletion past what it
     * typed itself is one backspace.
     */
    fun backspaces(length: Int): Int {
        val ofRange = length > 1 && length == selected
        selected = 0
        return when {
            length <= 0 || ofRange -> 0
            length > typed -> 1
            else -> length
        }
    }

    /**
     * `setSelection`: the arrow presses that make the move, negative for
     * left, at most [MAX_STEPS]. A selected range is not a cursor move, and
     * while [composing] the input method moves within its own text.
     */
    fun move(start: Int, end: Int, composing: Boolean): Int {
        if (composing || start < 0) return 0
        if (start != end) {
            selected = abs(end - start)
            return 0
        }
        val steps = (start - position).coerceIn(-MAX_STEPS, MAX_STEPS)
        if (steps != 0) typed = 0
        place(start)
        return steps
    }

    /** What the editor claims to hold before the cursor, at most [length] units: [ROOM] blanks, then [composing]. */
    fun before(length: Int, composing: String): String =
        (BLANKS + composing).takeLast(length.coerceAtLeast(0))

    /** What the editor claims to hold after the cursor, at most [length] units. */
    fun after(length: Int): String = BLANKS.take(length.coerceAtLeast(0))

    private fun place(at: Int) {
        // Far from home after much typing one way, it starts again from the middle.
        position = if (at in ROOM..(HOME * 2 - ROOM)) at else HOME
    }

    companion object {
        const val HOME = 10_000

        /** How much blank room is claimed on each side: more than one swipe crosses. */
        const val ROOM = 200

        /** The most arrow presses one move makes. */
        const val MAX_STEPS = TermInput.MAX_KEYS

        private val BLANKS = " ".repeat(ROOM)
    }
}
