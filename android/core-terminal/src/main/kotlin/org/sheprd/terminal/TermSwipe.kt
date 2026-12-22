package org.sheprd.terminal

import org.sheprd.model.Home
import kotlin.math.abs

/** Which sideways drags go to another pane, and when one does. Lengths are in dp. */
object TermSwipe {
    /** The room at each screen edge left to the system's back gesture, at least. */
    const val EDGE = 24f

    /** How fast a finger letting go must move, in dp a second, to go without covering [COMMIT] of the width. */
    const val FLING = 400f

    /** The share of the width a drag must cover. */
    const val COMMIT = 0.25f

    /** How much of a drag shows when there is nothing that way. */
    const val RESISTANCE = 0.25f

    /** Whether a drag that has moved [dx], [dy] is sideways, not a scroll. */
    fun isSideways(dx: Float, dy: Float): Boolean = dx != 0f && abs(dx) >= 2 * abs(dy)

    /** Whether a touch at [x] of a [width] wide window is clear of the back gesture, whose insets are [left] and [right]. */
    fun isClearOfEdges(x: Float, width: Float, left: Float, right: Float): Boolean =
        x >= maxOf(EDGE, left) && x <= width - maxOf(EDGE, right)

    /** The step a drag of [dx] makes: 1 to the next pane (a swipe left), -1 to the one before. */
    fun step(dx: Float): Int = if (dx < 0) 1 else if (dx > 0) -1 else 0

    /** Whether letting go at [dx] with [velocity] goes; a fling back the other way does not. */
    fun commits(dx: Float, velocity: Float, width: Float): Boolean {
        if (dx == 0f || width <= 0f) return false
        val along = if (dx > 0) velocity else -velocity
        return along >= FLING || (abs(dx) > width * COMMIT && along > -FLING)
    }
}

/** A pane a swipe goes to, with its title. */
data class TermStop(val pane: String, val title: String)

/** The panes a sideways swipe walks through: those of a tab, then of the next terminal tab of the workspace. */
object TermStops {
    /** Every pane of [terminals], in list order. */
    fun of(terminals: List<Home.TerminalRow>): List<TermStop> = terminals.flatMap { tab ->
        tab.panes.map { TermStop(it.pane, it.label?.takeIf(String::isNotBlank) ?: tab.label) }
    }

    /** The pane [step] away from [pane], without wrapping; null at either end, or when [pane] is gone. */
    fun next(terminals: List<Home.TerminalRow>, pane: String, step: Int): TermStop? {
        val stops = of(terminals)
        val at = stops.indexOfFirst { it.pane == pane }
        return if (at < 0 || step == 0) null else stops.getOrNull(at + step)
    }
}
