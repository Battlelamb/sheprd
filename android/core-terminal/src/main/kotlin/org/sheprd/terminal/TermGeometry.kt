package org.sheprd.terminal

import org.sheprd.model.TermSize

/**
 * The terminal's size on the phone and the size it is drawn at (iOS
 * `TerminalScreen.termSize`/`fit`). Lengths are in dp, a font's metrics as
 * ratios to its size: [cellRatio] a monospaced cell's width per dp of font
 * size, [lineRatio] a line's height per dp.
 */
object TermGeometry {
    /** The font size a phone-sized terminal is drawn at. */
    const val READABLE = 12f

    /** The room around the rows on each side. */
    const val PADDING = 8f

    const val MIN_FONT = 4f
    const val MAX_FONT = 14f

    /** The largest any terminal is drawn. */
    const val MAX_DRAWN = 28f

    private const val MIN_COLS = 20
    private const val MIN_ROWS = 5

    /** How long the room must hold still before the terminal is resized, so a keyboard sliding in resizes once. */
    const val SETTLE_MS = 250L

    /** The font size at which [columns] monospaced cells fill [width]. */
    fun fit(columns: Int, width: Float, cellRatio: Float): Float {
        if (columns <= 0 || cellRatio <= 0f) return 11f
        return (width / (columns * cellRatio)).coerceIn(MIN_FONT, MAX_FONT)
    }

    /** The font size a terminal held at [columns] is drawn at: they fill [width], so it is a little over the size asked for. */
    fun held(columns: Int, width: Float, cellRatio: Float): Float =
        if (columns <= 0 || cellRatio <= 0f) READABLE else (width / (columns * cellRatio)).coerceIn(MIN_FONT, MAX_DRAWN)

    /** The columns and rows that fit [width] × [height] at [points], or null when too small to be useful. */
    fun termSize(width: Float, height: Float, cellRatio: Float, lineRatio: Float, points: Float = READABLE): TermSize? {
        if (cellRatio <= 0f || lineRatio <= 0f) return null
        val usableWidth = width - PADDING * 2
        val cols = (usableWidth / (cellRatio * points)).toInt()
        if (cols < MIN_COLS) return null
        // Rows at the size the screen is then drawn at: fit to the width, so a little over what was asked.
        val drawn = held(cols, usableWidth, cellRatio)
        val rows = ((height - PADDING * 2) / (drawn * lineRatio)).toInt()
        if (rows < MIN_ROWS) return null
        return TermSize(cols = minOf(cols, 400), rows = minOf(rows, 200))
    }

    /** The font size drawn: fit to the width, then pinched, within 4–28. */
    fun drawn(fitted: Float, zoom: Float): Float = (fitted * zoom).coerceIn(MIN_FONT, MAX_DRAWN)
}

/** Lines a swipe scrolls the terminal's history (iOS `TerminalScreen.swipe`/`coast`). */
object TermScroll {
    /** Lines one wheel notch moves; a program reading the mouse takes each scroll as one notch. */
    const val NOTCH = 3

    /** The most notches one fling coasts. */
    const val COAST_LIMIT = 40

    /** How far ahead a fling carries, in seconds of its release velocity, as iOS predicts a scroll's end. */
    const val FLING_SECONDS = 0.3f

    /** Notches still to send for a drag of [translation] when [sent] went already, one per [line] of finger travel. */
    fun notches(translation: Float, line: Float, sent: Int): Int = (translation / line).toInt() - sent

    /** Notches a fling at [velocity] coasts after letting go. */
    fun coast(velocity: Float, line: Float): Int =
        if (line <= 0f) 0 else (velocity * FLING_SECONDS / line).toInt().coerceIn(-COAST_LIMIT, COAST_LIMIT)

    /** The pause before coast step [step], quickly then slowing, like momentum. */
    fun coastDelayMs(step: Int): Long = 25L + step * 6L
}

/**
 * What a terminal screen shows while it has no screen to draw: never a
 * spinner that waits forever (iOS `TermWait`). The computer's own refusal
 * comes first, then a link that is down, then a wait gone on too long.
 */
sealed class TermWait {
    data object Loading : TermWait()
    data class Refused(val reason: String) : TermWait()
    data class Unreachable(val reason: String) : TermWait()
    data object Slow : TermWait()

    /** The link to the computer, as the fleet sees it. */
    sealed class Link {
        data object Online : Link()
        data object Connecting : Link()
        data class Offline(val reason: String?) : Link()
        data object Revoked : Link()
        data object Outdated : Link()
    }

    /** What the screen says, or null while it only shows that it loads. */
    val message: String?
        get() = when (this) {
            Loading -> null
            is Refused -> reason
            is Unreachable -> reason
            Slow -> "The computer has not sent this terminal yet."
        }

    companion object {
        /** How long a terminal may take to show before the screen says so. */
        const val PATIENCE_MS = 8_000L

        fun of(problem: String?, link: Link?, waitedMs: Long): TermWait = when {
            problem != null -> Refused(problem)
            link == null -> Unreachable("The computer is not paired.")
            link is Link.Offline -> Unreachable(link.reason ?: "The computer is not reachable.")
            link == Link.Revoked -> Unreachable("This phone is no longer paired with the computer.")
            link == Link.Outdated -> Unreachable("The computer's Sheprd is too old for this app. Update it there.")
            waitedMs >= PATIENCE_MS -> Slow
            else -> Loading
        }
    }
}
