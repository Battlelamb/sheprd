package org.sheprd.remote.ui.terminal

import androidx.compose.runtime.Stable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableFloatStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.compose.ui.geometry.Offset
import org.sheprd.model.TermScreen
import org.sheprd.model.TermSize
import org.sheprd.terminal.TermCell
import org.sheprd.terminal.TermCells
import org.sheprd.terminal.TermGeometry
import org.sheprd.terminal.TermHandleDrag
import org.sheprd.terminal.TermHandles
import org.sheprd.terminal.TermSelecting
import org.sheprd.terminal.TermSelection

/**
 * What the terminal's grid shows and where (iOS `TerminalScreen`'s scroll
 * views and `TermSelecting`): the screen fit to the width and pinched larger
 * or smaller, scrolled within when it is taller or wider than the room, and
 * the cells a long press or the handles selected. Pixels throughout.
 */
@Stable
internal class TermViewport(val font: TermFont, private val density: Float) {
    /** Pinch zoom over the size that fits the width, and the pinch under way. */
    var zoom by mutableFloatStateOf(1f)
    var pinch by mutableFloatStateOf(1f)

    private var offsetX by mutableFloatStateOf(0f)
    private var offsetY by mutableFloatStateOf(0f)

    /** A taller screen opens on its last line and stays there as output grows. */
    private var atBottom by mutableStateOf(true)

    var selection by mutableStateOf<TermSelection?>(null)

    /** The word a long press began on, which its drag extends from. */
    var pressed: TermSelection? = null

    /** The handle the finger holds. */
    var held: TermHandleDrag? = null

    var screen by mutableStateOf<TermScreen?>(null)
        private set
    var termSize by mutableStateOf<TermSize?>(null)
    var width by mutableFloatStateOf(0f)
    var height by mutableFloatStateOf(0f)

    private var selecting: TermSelecting? = null

    val padding: Float get() = TermGeometry.PADDING * density
    private val knob: Float get() = 8f * density
    private val reach: Float get() = 44f * density

    fun selecting(): TermSelecting? {
        val screen = screen ?: return null
        selecting?.takeIf { it.screen === screen }?.let { return it }
        return TermSelecting(screen).also { selecting = it }
    }

    /** The text highlighted now, on the screen shown now. */
    fun selectedText(): String? {
        val current = selection ?: return null
        return selecting()?.text(current)
    }

    /** A new screen: a selection follows its text when output scrolled it, and ends when that text changed. */
    fun show(next: TermScreen) {
        val old = screen
        screen = next
        val current = selection ?: return
        if (old == null || old === next) return
        val followed = TermSelection.on(next).following(current, old)
        if (followed == null) {
            selection = null
            pressed = null
            held = null
            return
        }
        val move = followed.anchor.row - current.anchor.row
        if (move == 0) return
        selection = followed
        pressed = pressed?.moved(move)
        held = held?.moved(move)
    }

    val columns: Int get() = screen?.let { TermCells.fitColumns(it, termSize) } ?: 0

    /** The font size the grid is drawn at, in pixels. */
    val size: Float
        get() {
            val fitted = TermGeometry.fit(columns, width / density - TermGeometry.PADDING * 2, font.cellRatio)
            return TermGeometry.drawn(fitted, zoom * pinch) * density
        }

    val cellWidth: Float get() = font.cellRatio * size
    val lineHeight: Float get() = font.lineRatio * size

    private val contentWidth: Float get() = columns * cellWidth + padding * 2
    private val contentHeight: Float get() = (screen?.rows?.size ?: 0) * lineHeight + padding * 2
    private val maxX: Float get() = (contentWidth - width).coerceAtLeast(0f)
    private val maxY: Float get() = (contentHeight - height).coerceAtLeast(0f)

    val scrollX: Float get() = offsetX.coerceIn(0f, maxX)
    val scrollY: Float get() = if (atBottom) maxY else offsetY.coerceIn(0f, maxY)

    /**
     * Held at the phone's size and all on screen: a swipe scrolls the
     * terminal's own history instead of this view.
     */
    val fits: Boolean
        get() {
            val held = termSize ?: return false
            return columns <= held.cols && contentHeight <= height + 1
        }

    val scrollable: Boolean get() = maxX > 0f || maxY > 0f

    fun frame(): TermFrame? {
        val screen = screen ?: return null
        return TermFrame(
            screen = screen, size = size, cellWidth = cellWidth, lineHeight = lineHeight,
            originX = padding - scrollX, originY = padding - scrollY, width = width, height = height,
            paper = TermColors.paper(screen),
        )
    }

    /** Scrolls the view by a finger's move, returning what it could not take. */
    fun scrollBy(dx: Float, dy: Float): Offset {
        val fromX = scrollX
        val fromY = scrollY
        offsetX = (fromX - dx).coerceIn(0f, maxX)
        offsetY = (fromY - dy).coerceIn(0f, maxY)
        atBottom = offsetY >= maxY - 0.5f
        return Offset(dx - (fromX - offsetX), dy - (fromY - offsetY))
    }

    fun resetZoom() {
        zoom = 1f
        pinch = 1f
    }

    fun endPinch() {
        zoom = (zoom * pinch).coerceIn(0.5f, 3f)
        pinch = 1f
    }

    /** A point in the view, on the grid. */
    fun grid(point: Offset): Offset = Offset(point.x + scrollX - padding, point.y + scrollY - padding)

    fun cell(point: Offset): TermCell {
        val at = grid(point)
        return TermCell.at(at.x, at.y, cellWidth, lineHeight)
    }

    fun handles(): TermHandles? = selection?.let { TermHandles(it, cellWidth, lineHeight, knob, reach) }

    /** A point on the grid, in the view. */
    fun view(x: Float, y: Float): Offset = Offset(x - scrollX + padding, y - scrollY + padding)
}
