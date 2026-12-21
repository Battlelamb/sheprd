package org.sheprd.terminal

import kotlin.math.hypot
import kotlin.math.max
import kotlin.math.min

/** A rectangle in the grid's own pixels. */
data class TermRect(val left: Float, val top: Float, val right: Float, val bottom: Float) {
    val centerX: Float get() = (left + right) / 2
    val centerY: Float get() = (top + bottom) / 2

    fun union(other: TermRect) =
        TermRect(min(left, other.left), min(top, other.top), max(right, other.right), max(bottom, other.bottom))

    fun outset(by: Float) = TermRect(left - by, top - by, right + by, bottom + by)

    fun contains(x: Float, y: Float) = x in left..right && y in top..bottom
}

/**
 * A selection's two handles on the cell grid (iOS `TermHandles`): a bar a
 * row tall at each end, the start's left of its first cell with a knob
 * above, the end's right of its last cell with a knob below. Sizes are in
 * pixels: [knob] is the knob's diameter, [reach] a fingertip.
 */
class TermHandles(
    val selection: TermSelection,
    val cellWidth: Float,
    val cellHeight: Float,
    val knob: Float,
    val reach: Float,
) {
    fun bar(end: TermSelection.End): TermRect {
        val at = if (end == TermSelection.End.START) selection.start else selection.end
        val x = (if (end == TermSelection.End.START) at.col else at.col + 1) * cellWidth
        val y = at.row * cellHeight
        return TermRect(x, y, x, y + cellHeight)
    }

    fun knob(end: TermSelection.End): TermRect {
        val bar = bar(end)
        val top = if (end == TermSelection.End.START) bar.top - knob else bar.bottom
        return TermRect(bar.centerX - knob / 2, top, bar.centerX + knob / 2, top + knob)
    }

    /** Where a touch grabs the handle: its bar and knob with room around them, at least [reach] each way. */
    fun target(end: TermSelection.End): TermRect {
        val handle = bar(end).union(knob(end))
        val height = max(reach, handle.bottom - handle.top + knob * 2)
        return TermRect(handle.centerX - reach / 2, handle.centerY - height / 2, handle.centerX + reach / 2, handle.centerY + height / 2)
    }

    /** The handle a touch at ([x], [y]) grabs: of those whose target holds it, the nearer. */
    fun endAt(x: Float, y: Float): TermSelection.End? {
        fun distance(end: TermSelection.End): Float {
            val handle = bar(end).union(knob(end))
            return hypot(x - handle.centerX, max(max(handle.top - y, 0f), y - handle.bottom))
        }
        return TermSelection.End.entries.filter { target(it).contains(x, y) }.minByOrNull { distance(it) }
    }

    /** Whether ([x], [y]) is on a handle itself rather than on the cells its target reaches over. */
    fun isOnHandle(x: Float, y: Float): Boolean =
        TermSelection.End.entries.any { bar(it).union(knob(it)).outset(knob).contains(x, y) }

    /** The selection's rows with both handles, which the copy menu keeps clear of. */
    val bounds: TermRect
        get() = bar(TermSelection.End.START).union(knob(TermSelection.End.START))
            .union(bar(TermSelection.End.END)).union(knob(TermSelection.End.END))
}

/**
 * A handle the finger holds (iOS `TermHandleDrag`): the end it grabbed
 * follows the finger cell by cell, the other stays, and the two swap if they
 * cross. [offsetX]/[offsetY] keep the handle from jumping when grabbed by its knob.
 */
data class TermHandleDrag(val fixed: TermCell, val offsetX: Float, val offsetY: Float) {
    fun selection(x: Float, y: Float, handles: TermHandles, on: TermSelecting): TermSelection {
        val moved = TermCell.at(x - offsetX, y - offsetY, handles.cellWidth, handles.cellHeight)
        return on.whole(TermSelection(fixed, moved))
    }

    /** Moved with the screen's text by [rows]. */
    fun moved(rows: Int) = copy(fixed = fixed.copy(row = fixed.row + rows))

    companion object {
        /** How far a tapping finger may wander, in the same units as the handles. */
        fun isTap(fromX: Float, fromY: Float, toX: Float, toY: Float, slop: Float) = hypot(toX - fromX, toY - fromY) <= slop

        /** Grabs the handle under ([x], [y]), if any. */
        fun grab(handles: TermHandles, x: Float, y: Float): TermHandleDrag? {
            val end = handles.endAt(x, y) ?: return null
            val selection = handles.selection
            val moving = if (end == TermSelection.End.START) selection.start else selection.end
            val fixed = if (end == TermSelection.End.START) selection.end else selection.start
            return TermHandleDrag(
                fixed = fixed,
                offsetX = x - (moving.col + 0.5f) * handles.cellWidth,
                offsetY = y - (moving.row + 0.5f) * handles.cellHeight,
            )
        }
    }
}
