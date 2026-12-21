package org.sheprd.terminal

import org.sheprd.model.TermScreen
import kotlin.math.floor

/** A cell on the terminal grid. */
data class TermCell(val row: Int, val col: Int) : Comparable<TermCell> {
    override fun compareTo(other: TermCell): Int =
        if (row != other.row) row.compareTo(other.row) else col.compareTo(other.col)

    companion object {
        /** The cell under ([x], [y]) on a grid of [cellWidth] × [cellHeight] cells; above or left of it is its first row or column. */
        fun at(x: Float, y: Float, cellWidth: Float, cellHeight: Float) = TermCell(
            row = maxOf(0, floor(y / cellHeight).toInt()),
            col = maxOf(0, floor(x / cellWidth).toInt()),
        )
    }
}

/**
 * Cells selected on a terminal screen, as terminals select (iOS
 * `TermSelection`): from where a long press began ([anchor]) to where the
 * finger is ([head]), in reading order, by cell.
 */
data class TermSelection(val anchor: TermCell, val head: TermCell) {
    enum class End { START, END }

    val start: TermCell get() = minOf(anchor, head)
    val end: TermCell get() = maxOf(anchor, head)

    /** The columns selected in [row], whose last cell is [last]. */
    fun columnsIn(row: Int, last: Int): IntRange? {
        if (row < start.row || row > end.row) return null
        val from = if (row == start.row) start.col else 0
        val to = if (row == end.row) end.col else last
        return if (from <= to) from..to else null
    }

    /** The same cells [rows] rows down, or up when negative. */
    fun moved(rows: Int) = TermSelection(anchor.copy(row = anchor.row + rows), head.copy(row = head.row + rows))

    companion object {
        /** The selection of a [TermScreen] and its operations. */
        fun on(screen: TermScreen) = TermSelecting(screen)
    }
}

/** Selection on one screen's text (iOS `TermScreen` selection extension). */
class TermSelecting(val screen: TermScreen) {
    private val laid: List<List<TermCells.Laid>> by lazy { screen.rows.map { TermCells.laidOut(it) } }
    private val spans: List<Int> by lazy { laid.map { row -> row.sumOf { it.cells } } }

    /** The word under a long press: the non-blank characters touching its cell, or the cell alone. */
    fun word(at: TermCell): TermSelection {
        val alone = TermSelection(at, at)
        val row = laid.getOrNull(at.row) ?: return alone
        val index = row.indexOfFirst { at.col < it.column + it.cells }
        if (index < 0 || row[index].column > at.col || row[index].character.isBlank()) return alone
        var first = index
        while (first > 0 && !row[first - 1].character.isBlank()) first -= 1
        var last = index
        while (last + 1 < row.size && !row[last + 1].character.isBlank()) last += 1
        return TermSelection(TermCell(at.row, row[first].column), TermCell(at.row, row[last].column + row[last].cells - 1))
    }

    /** The word under a long press extended to [to]: back past the word it keeps the word's end, otherwise its start. */
    fun extending(word: TermSelection, to: TermCell): TermSelection = whole(
        if (to < word.start) TermSelection(word.end, to) else TermSelection(word.start, maxOf(to, word.end)),
    )

    /**
     * [selection] on the screen's cells and on whole characters, keeping which
     * end is the anchor. Ends in the blank past a row's text move to the text
     * between them; with no text between them, both stay.
     */
    fun whole(selection: TermSelection): TermSelection {
        val rows = screen.rows
        val widest = maxOf(screen.columns, spans.maxOrNull() ?: 0, 1)
        fun onScreen(p: TermCell) = TermCell(
            row = p.row.coerceIn(0, maxOf(rows.size - 1, 0)),
            col = p.col.coerceIn(0, widest - 1),
        )
        fun snapped(p: TermCell, toLast: Boolean): TermCell {
            val character = laid.getOrNull(p.row)?.firstOrNull { p.col < it.column + it.cells } ?: return p
            return TermCell(p.row, if (toLast) character.column + character.cells - 1 else character.column)
        }
        val anchor = onScreen(selection.anchor)
        val head = onScreen(selection.head)
        var start = minOf(anchor, head)
        var end = maxOf(anchor, head)
        if (rows.isNotEmpty()) {
            // A blank row's last cell is -1: none.
            end = end.copy(col = minOf(end.col, spans[end.row] - 1))
            while (end.col < 0 && end.row > start.row) end = TermCell(end.row - 1, spans[end.row - 1] - 1)
            while (start.col >= spans[start.row] && start.row < end.row) start = TermCell(start.row + 1, 0)
        }
        if (start > end) {
            return TermSelection(snapped(anchor, toLast = anchor > head), snapped(head, toLast = head >= anchor))
        }
        val first = snapped(start, toLast = false)
        val last = snapped(end, toLast = true)
        return if (head >= anchor) TermSelection(first, last) else TermSelection(last, first)
    }

    /** Whether [at] is a highlighted cell of [selection]: a row between its ends is highlighted as far as its text. */
    fun highlights(selection: TermSelection, at: TermCell): Boolean {
        val span = spans.getOrNull(at.row) ?: return false
        return selection.columnsIn(at.row, span - 1)?.contains(at.col) == true
    }

    /** The highlighted columns of [row], as far as its text. */
    fun highlighted(selection: TermSelection, row: Int): IntRange? {
        val span = spans.getOrNull(row) ?: return null
        return selection.columnsIn(row, span - 1)
    }

    /** Every cell on the screen, ending at the last row's last cell. */
    val everything: TermSelection
        get() {
            val last = spans.lastOrNull() ?: 0
            return TermSelection(TermCell(0, 0), TermCell(maxOf(screen.rows.size - 1, 0), maxOf(last - 1, 0)))
        }

    /** The selected text: a line per row without its trailing blanks, a character partly selected included whole. */
    fun text(selection: TermSelection): String {
        val whole = whole(selection)
        return laid.indices.mapNotNull { index ->
            val columns = whole.columnsIn(index, Int.MAX_VALUE - 1) ?: return@mapNotNull null
            laid[index]
                .filter { it.column <= columns.last && columns.first < it.column + it.cells }
                .joinToString("") { it.character }
                .trimEnd()
        }.joinToString("\n")
    }

    /**
     * [selection], made on [old], on this screen: where its rows' text is now,
     * moved by the nearest whole rows when output scrolled it (up first), or
     * null when that text changed or left the screen (iOS `TermSelectionFollow`).
     */
    fun following(selection: TermSelection, old: TermScreen): TermSelection? {
        val first = selection.start.row
        val last = selection.end.row
        if (first < 0 || last >= old.rows.size) return null
        val wanted = (first..last).map { line(old.rows[it]) }
        val rows = screen.rows
        val moves = sequenceOf(0) + (1 until maxOf(rows.size, 1)).asSequence().flatMap { sequenceOf(-it, it) }
        val move = moves.firstOrNull { move ->
            first + move >= 0 && last + move < rows.size &&
                (first..last).withIndex().all { (i, row) -> line(rows[row + move]) == wanted[i] }
        } ?: return null
        return selection.moved(move)
    }

    private fun line(row: List<TermScreen.Run>) = row.joinToString("") { it.text }
}
