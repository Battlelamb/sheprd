package org.sheprd.remote.ui.terminal

import androidx.compose.runtime.Stable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableFloatStateOf
import androidx.compose.runtime.mutableIntStateOf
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
import org.sheprd.terminal.TermHeld
import org.sheprd.terminal.TermPinch
import org.sheprd.terminal.TermSelecting
import org.sheprd.terminal.TermSelection

/**
 * What the terminal's grid shows and where (iOS `TerminalScreen`'s scroll
 * views and `TermSelecting`): a terminal held at the phone's size drawn at
 * the person's text size, any other screen fit to the width and pinched
 * larger or smaller, scrolled within when it is taller or wider than the
 * room, and the cells a long press or the handles selected. Pixels
 * throughout, but for [points].
 */
@Stable
internal class TermViewport(font: TermFont, colors: TermColors, points: Int, private val density: Float) {
    var font by mutableStateOf(font)
        private set
    var colors by mutableStateOf(colors)
        private set

    /** The person's text size, which a terminal held at the phone's size is drawn at. */
    var points by mutableIntStateOf(points)
        private set

    /** Pinch zoom over the size that fits the width, for a terminal the phone does not hold, and the pinch under way. */
    var zoom by mutableFloatStateOf(1f)
        private set
    var pinch by mutableFloatStateOf(1f)
        private set

    private val holding = TermHeld()

    /** The computer holds the terminal at the phone's size, so a pinch resizes it instead of zooming. */
    var phoneSized by mutableStateOf(false)
        private set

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
        private set
    var width by mutableFloatStateOf(0f)
        private set
    var height by mutableFloatStateOf(0f)
        private set

    private var selecting: TermSelecting? = null

    val padding: Float get() = TermGeometry.PADDING * density
    private val knob: Float get() = 8f * density
    private val reach: Float get() = 44f * density

    /** The room the view has. */
    fun room(width: Int, height: Int) {
        this.width = width.toFloat()
        this.height = height.toFloat()
        judge()
    }

    /** The size the computer was last asked for. */
    fun asked(size: TermSize?) {
        termSize = size
        judge()
    }

    fun style(font: TermFont, colors: TermColors, points: Int) {
        this.font = font
        this.colors = colors
        this.points = points
        judge()
    }

    /** A resized terminal had long enough to show its new size. */
    fun settled() {
        holding.settled()
        phoneSized = holding.held
    }

    private fun judge() {
        holding.ask(termSize ?: wanted)
        phoneSized = holding.held
    }

    /** The columns and rows that fit the room at [points]. */
    fun sizeAt(points: Int): TermSize? =
        TermGeometry.termSize(width / density, height / density, font.cellRatio, font.lineRatio, points.toFloat())

    /** The size to ask the computer for, or null when the room is too small for a useful one. */
    val wanted: TermSize? get() = TermPinch.fitting(points, ::sizeAt)?.let(::sizeAt)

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
        holding.show(next)
        phoneSized = holding.held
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

    val columns: Int
        get() = if (phoneSized) heldColumns else screen?.let { TermCells.fitColumns(it, termSize) } ?: 0

    /** At the size being asked for, so the text never waits for the computer to change size. */
    private val heldColumns: Int get() = (wanted ?: termSize)?.cols ?: 0

    /** The font size the grid is drawn at, in pixels. */
    val size: Float
        get() {
            val room = width / density - TermGeometry.PADDING * 2
            if (phoneSized) return TermGeometry.held(heldColumns, room, font.cellRatio) * pinch * density
            val fitted = TermGeometry.fit(columns, room, font.cellRatio)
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

    /** Wider than the room, so a sideways drag scrolls it. */
    val scrollsSideways: Boolean get() = maxX > 0.5f

    fun frame(): TermFrame? {
        val screen = screen ?: return null
        return TermFrame(
            screen = screen, size = size, cellWidth = cellWidth, lineHeight = lineHeight,
            originX = padding - scrollX, originY = padding - scrollY, width = width, height = height,
            colors = colors,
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

    fun zoomBy(by: Float) {
        pinch = (pinch * by).coerceIn(0.5f / zoom, 3f / zoom)
    }

    fun endZoom() {
        zoom = (zoom * pinch).coerceIn(0.5f, 3f)
        pinch = 1f
    }

    /** Scales the text live, keeping the cell that was under the fingers at [from] under them at [to]. */
    fun sizeBy(by: Float, from: Offset, to: Offset) {
        val at = grid(from)
        val column = at.x / cellWidth
        val row = at.y / lineHeight
        val most = TermPinch.fitting(TermPinch.MAX, ::sizeAt) ?: shownPoints
        pinch = TermPinch.live(shownPoints, pinch * by, most) / shownPoints
        atBottom = false
        offsetX = (column * cellWidth + padding - to.x).coerceIn(0f, maxX)
        offsetY = (row * lineHeight + padding - to.y).coerceIn(0f, maxY)
    }

    /** The text size drawn at rest: smaller than [points] when that leaves too little room, as in landscape. */
    private val shownPoints: Int get() = TermPinch.fitting(points, ::sizeAt) ?: points

    /** The whole point the pinch under way would end on. */
    val pinchedPoints: Int get() = TermPinch.snapped(shownPoints * pinch)

    /** The text is that size at once; the terminal is asked for the size that fits once it settles. */
    fun resize(points: Int) {
        this.points = points
        pinch = 1f
        offsetX = 0f
        offsetY = 0f
        atBottom = true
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
