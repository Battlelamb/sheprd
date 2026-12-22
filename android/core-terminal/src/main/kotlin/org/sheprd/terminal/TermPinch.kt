package org.sheprd.terminal

import org.sheprd.model.TermScreen
import org.sheprd.model.TermSize
import kotlin.math.roundToInt

/** The terminal's text size as a pinch changes it: whole points from [MIN] to [MAX]. */
object TermPinch {
    const val MIN = 6
    const val MAX = 24
    const val DEFAULT = 12

    /** A saved size, kept within what a pinch reaches. */
    fun valid(points: Int?): Int = (points ?: DEFAULT).coerceIn(MIN, MAX)

    /** The size [scale] times [points], live, not past [most]. */
    fun live(points: Int, scale: Float, most: Int = MAX): Float =
        (points * scale).coerceIn(MIN.toFloat(), most.coerceIn(MIN, MAX).toFloat())

    /** The whole point a pinch at [live] ends on. */
    fun snapped(live: Float): Int = live.roundToInt().coerceIn(MIN, MAX)

    /**
     * The largest size up to [wanted] whose terminal [sizeAt] finds useful. No
     * smaller than the default is tried, so a keyboard in landscape leaves the
     * terminal alone instead of shrinking its text.
     */
    fun fitting(wanted: Int, sizeAt: (Int) -> TermSize?): Int? =
        (wanted downTo minOf(wanted, DEFAULT)).firstOrNull { sizeAt(it) != null }
}

/**
 * Whether the computer holds a terminal at the size this phone asked for, as
 * far as its screens tell: one wider or taller than asked was refused, or
 * belongs to a program that would not. After a resize the old screen may
 * still come for a moment, which is not yet a refusal ([settling]).
 */
class TermHeld {
    private var asked: TermSize? = null
    private var columns = 0
    private var rows = 0
    private var shown = false

    var held: Boolean = false
        private set

    /** The terminal was held and has yet to show the size asked for last; [settled] ends the wait. */
    var settling: Boolean = false
        private set

    fun ask(size: TermSize?) {
        if (size == asked) return
        settling = held && size != null
        asked = size
        judge()
    }

    fun show(screen: TermScreen) {
        columns = maxOf(screen.columns, screen.rows.maxOfOrNull { TermCells.span(it) } ?: 0)
        rows = screen.rows.size
        shown = true
        judge()
    }

    /** It had long enough. */
    fun settled() {
        settling = false
        judge()
    }

    private fun judge() {
        val size = asked
        val fits = shown && size != null && columns <= size.cols && rows <= size.rows
        if (fits) settling = false
        held = fits || (held && settling)
    }

    companion object {
        /** How long a resized terminal may take to show its new size. */
        const val SETTLE_MS = 2_000L
    }
}
