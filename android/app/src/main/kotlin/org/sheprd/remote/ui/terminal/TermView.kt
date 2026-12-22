package org.sheprd.remote.ui.terminal

import android.os.SystemClock
import androidx.compose.animation.core.AnimationState
import androidx.compose.animation.core.animateDecay
import androidx.compose.animation.core.exponentialDecay
import androidx.compose.foundation.gestures.awaitEachGesture
import androidx.compose.foundation.gestures.awaitFirstDown
import androidx.compose.foundation.gestures.calculateCentroid
import androidx.compose.foundation.gestures.calculatePan
import androidx.compose.foundation.gestures.calculateZoom
import androidx.compose.foundation.layout.Box
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.ui.Modifier
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Rect
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.hapticfeedback.HapticFeedbackType
import androidx.compose.ui.input.pointer.AwaitPointerEventScope
import androidx.compose.ui.input.pointer.PointerId
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.input.pointer.util.VelocityTracker
import androidx.compose.ui.layout.LayoutCoordinates
import androidx.compose.ui.layout.onGloballyPositioned
import androidx.compose.ui.platform.LocalHapticFeedback
import androidx.compose.ui.platform.LocalTextToolbar
import androidx.compose.ui.platform.TextToolbar
import androidx.compose.ui.platform.TextToolbarStatus
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.draw.drawBehind
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Job
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import org.sheprd.model.TermScreen
import org.sheprd.terminal.TermCells
import org.sheprd.terminal.TermHandleDrag
import org.sheprd.terminal.TermPinch
import org.sheprd.terminal.TermScroll

/** What the grid's gestures do outside it. */
internal class TermViewActions(
    /** Scrolls the terminal's history by lines, above zero going back. */
    val scroll: (Int) -> Unit,
    /** A tap with nothing selected: the keyboard comes up, or goes down. Returns what puts it back, for a tap that turns out to be the first of two. */
    val tap: () -> (() -> Unit),
    /** A pinch passed a whole point on its way to this text size. */
    val sizing: (points: Int) -> Unit,
    /** A pinch or a double tap ended on this text size. */
    val sized: (points: Int) -> Unit,
    val copy: (String) -> Unit,
    val paste: () -> Unit,
)

/**
 * The pane's screen drawn as a cell grid, full bleed (iOS Terminal A): a
 * swipe scrolls the terminal's history a notch per line and coasts when let
 * go, or scrolls this view when the screen is larger than the room; a swipe
 * sideways goes to the next pane ([TermPager]); a pinch resizes a terminal
 * held at the phone's size and zooms any other, and a double tap resets
 * either; a long press selects by cell, with handles and the system's copy
 * menu, while the keyboard stays up.
 */
@Composable
internal fun TermView(
    screen: TermScreen,
    viewport: TermViewport,
    pager: TermPager,
    actions: TermViewActions,
    accent: Color,
    modifier: Modifier = Modifier,
) {
    val toolbar = LocalTextToolbar.current
    val haptics = LocalHapticFeedback.current
    val scope = rememberCoroutineScope()
    val latest by rememberUpdatedState(actions)
    val gestures = remember(viewport, pager) { TermGestures(viewport, pager, scope) }
    gestures.toolbar = toolbar
    gestures.actions = latest
    gestures.longPressed = { haptics.performHapticFeedback(HapticFeedbackType.LongPress) }

    LaunchedEffect(screen) {
        viewport.show(screen)
        // Output that scrolled the selection moves the open menu with it.
        if (viewport.selection == null) toolbar.hide()
        else if (toolbar.status == TextToolbarStatus.Shown && viewport.held == null) gestures.showMenu()
    }

    Box(
        modifier
            .onGloballyPositioned { gestures.coordinates = it }
            // What screen readers read: hidden text (SGR 8, such as a password prompt's) is blank, as drawn.
            .semantics { contentDescription = screen.rows.joinToString("\n") { row -> TermCells.laidOut(row).joinToString("") { it.character } } }
            .pointerInput(gestures) {
                val slop = viewConfiguration.touchSlop
                val longPress = viewConfiguration.longPressTimeoutMillis
                awaitEachGesture { with(gestures) { handle(slop, longPress) } }
            }
            .slidesWith(pager)
            .drawBehind { drawTerminal(viewport, accent) },
    )
}

/** The grid's touch handling, one gesture at a time (iOS `TermSelecting` and `TerminalScreen.swipe`). */
private class TermGestures(private val viewport: TermViewport, private val pager: TermPager, private val scope: CoroutineScope) {
    lateinit var toolbar: TextToolbar
    lateinit var actions: TermViewActions
    var longPressed: () -> Unit = {}
    var coordinates: LayoutCoordinates? = null
    private var coasting: Job? = null
    private var pendingTap: Job? = null
    private var lastTapAt = 0L

    /** Takes back what the last tap did, should another follow. */
    private var undoTap: (() -> Unit)? = null

    private enum class Kind { TAP, DRAG, SWIPE, PINCH, LONG_PRESS }

    suspend fun AwaitPointerEventScope.handle(slop: Float, longPress: Long) {
        val down = awaitFirstDown(requireUnconsumed = false)
        coasting?.cancel()
        if (grabHandle(down.id, down.position, slop)) return
        // Still past the long press timeout: a long press.
        val kind = withTimeoutOrNull(longPress) { classify(down.id, down.position, slop) } ?: Kind.LONG_PRESS
        when (kind) {
            Kind.TAP -> tap(down.position)
            // A second finger landing mid-drag turns it into a pinch.
            Kind.DRAG -> if (drag(down.id, down.position)) pinch()
            Kind.SWIPE -> if (with(pager) { follow(down.id, down.position) }) pinch()
            Kind.PINCH -> pinch()
            Kind.LONG_PRESS -> select(down.id, down.position)
        }
    }

    /** What a touch turns out to be before the long press timeout: a second finger, a move past the slop, or a lift. */
    private suspend fun AwaitPointerEventScope.classify(id: PointerId, start: Offset, slop: Float): Kind {
        while (true) {
            val event = awaitPointerEvent()
            if (event.changes.count { it.pressed } > 1) return Kind.PINCH
            val change = event.changes.firstOrNull { it.id == id } ?: return Kind.TAP
            if (!change.pressed) return Kind.TAP
            val moved = change.position - start
            if (moved.getDistance() > slop) return if (swipes(start, moved)) Kind.SWIPE else Kind.DRAG
        }
    }

    /** Whether a drag goes to another pane: not one that scrolls a screen wider than the room, nor while selecting. */
    private fun swipes(start: Offset, moved: Offset): Boolean =
        viewport.selection == null && !viewport.scrollsSideways && pager.takes(start, moved)

    /** A handle follows the finger cell by cell, the menu hidden until it lets go. */
    private suspend fun AwaitPointerEventScope.grabHandle(id: PointerId, start: Offset, slop: Float): Boolean {
        val handles = viewport.handles() ?: return false
        val selecting = viewport.selecting() ?: return false
        val at = viewport.grid(start)
        val drag = TermHandleDrag.grab(handles, at.x, at.y) ?: return false
        viewport.held = drag
        toolbar.hide()
        var tapping = true
        var last = start
        while (true) {
            val change = awaitPointerEvent().changes.firstOrNull { it.id == id } ?: break
            if (!change.pressed) break
            change.consume()
            last = change.position
            if (!TermHandleDrag.isTap(start.x, start.y, last.x, last.y, slop)) tapping = false
            val held = viewport.held ?: break
            val point = viewport.grid(last)
            viewport.selection = held.selection(point.x, point.y, handles, selecting)
        }
        viewport.held = null
        val lifted = viewport.grid(last)
        if (tapping && !handles.isOnHandle(lifted.x, lifted.y)) tap(start) else showMenu()
        return true
    }

    /** A long press selects the word under it, its drag extends that by cell, and letting go shows the copy menu. */
    private suspend fun AwaitPointerEventScope.select(id: PointerId, start: Offset) {
        val selecting = viewport.selecting() ?: return
        val word = selecting.whole(selecting.word(viewport.cell(start)))
        viewport.pressed = word
        viewport.selection = word
        toolbar.hide()
        longPressed()
        while (true) {
            val change = awaitPointerEvent().changes.firstOrNull { it.id == id } ?: break
            if (!change.pressed) break
            change.consume()
            val pressed = viewport.pressed ?: break
            viewport.selection = selecting.extending(pressed, viewport.cell(change.position))
        }
        showMenu()
    }

    /**
     * Dragging down goes back into the terminal's history a notch per line of
     * finger travel, and letting go coasts on; a screen larger than the room,
     * or one with a selection, scrolls this view instead. Returns true when a
     * second finger landed, which leaves the rest of the gesture to [pinch].
     */
    private suspend fun AwaitPointerEventScope.drag(id: PointerId, start: Offset): Boolean {
        val velocity = VelocityTracker()
        val history = viewport.fits && viewport.selection == null
        val line = viewport.lineHeight
        var last = start
        var sent = 0
        while (true) {
            val event = awaitPointerEvent()
            if (event.changes.count { it.pressed } > 1) return true
            val change = event.changes.firstOrNull { it.id == id } ?: break
            if (!change.pressed) break
            change.consume()
            velocity.addPosition(change.uptimeMillis, change.position)
            if (history) {
                val count = TermScroll.notches(change.position.y - start.y, line, sent)
                notches(count)
                sent += count
            } else {
                viewport.scrollBy(change.position.x - last.x, change.position.y - last.y)
            }
            last = change.position
        }
        val fling = velocity.calculateVelocity()
        if (history) {
            coast(TermScroll.coast(fling.y, line))
        } else if (viewport.scrollable) {
            coasting = scope.launch {
                var previous = Offset.Zero
                AnimationState(Offset.Zero.y, fling.y).animateDecay(exponentialDecay()) {
                    val now = Offset(0f, value)
                    viewport.scrollBy(0f, now.y - previous.y)
                    previous = now
                }
            }
        }
        return false
    }

    private suspend fun AwaitPointerEventScope.pinch() {
        toolbar.hide()
        if (viewport.phoneSized) resize() else zoom()
    }

    /** Scales the text live and, let go, leaves it on a whole point, which the terminal is then sized for. */
    private suspend fun AwaitPointerEventScope.resize() {
        var points = viewport.pinchedPoints
        var pinched = false
        while (true) {
            val event = awaitPointerEvent()
            if (event.changes.none { it.pressed }) break
            val by = event.calculateZoom()
            if (by != 1f) {
                viewport.sizeBy(by, event.calculateCentroid(useCurrent = false), event.calculateCentroid())
                val now = viewport.pinchedPoints
                if (now != points || !pinched) actions.sizing(now)
                points = now
                pinched = true
            }
            event.changes.forEach { it.consume() }
        }
        if (pinched) actions.sized(points)
    }

    /** Zooms the view of a terminal that keeps its own size. */
    private suspend fun AwaitPointerEventScope.zoom() {
        while (true) {
            val event = awaitPointerEvent()
            if (event.changes.none { it.pressed }) break
            val zoom = event.calculateZoom()
            if (zoom != 1f) viewport.zoomBy(zoom)
            val pan = event.calculatePan()
            if (pan != Offset.Zero) viewport.scrollBy(pan.x, pan.y)
            event.changes.forEach { it.consume() }
        }
        viewport.endZoom()
    }

    /**
     * A tap types: it brings the keyboard up, and takes it down; with a
     * selection, a tap inside shows the menu again and one outside clears it.
     * A double tap goes back to the default text size, taking back what its
     * first tap did, or to the fitted size while zoomed.
     */
    private fun tap(at: Offset) {
        val selection = viewport.selection
        if (selection != null) {
            val selecting = viewport.selecting()
            if (selecting?.highlights(selection, viewport.cell(at)) == true) {
                showMenu()
            } else {
                viewport.selection = null
                toolbar.hide()
            }
            return
        }
        val now = SystemClock.uptimeMillis()
        if (viewport.phoneSized) {
            val undo = undoTap
            if (undo != null && now - lastTapAt < DOUBLE_TAP_MS) {
                undoTap = null
                undo()
                if (viewport.points != TermPinch.DEFAULT) actions.sized(TermPinch.DEFAULT)
            } else {
                // Acts at once: waiting to see whether another tap comes would make every tap slow.
                undoTap = actions.tap()
                lastTapAt = now
            }
            return
        }
        if (viewport.zoom == 1f) {
            actions.tap()
            return
        }
        if (pendingTap?.isActive == true && now - lastTapAt < DOUBLE_TAP_MS) {
            pendingTap?.cancel()
            viewport.resetZoom()
            return
        }
        lastTapAt = now
        pendingTap = scope.launch {
            delay(DOUBLE_TAP_MS)
            actions.tap()
        }
    }

    /** Sends [count] notches as separate scrolls, above zero going back. */
    private fun notches(count: Int) {
        repeat(kotlin.math.abs(count)) { actions.scroll(Integer.signum(count) * TermScroll.NOTCH) }
    }

    /** Sends [count] notches one by one, quickly then slowing, like momentum; a selection stops it. */
    private fun coast(count: Int) {
        if (count == 0) return
        coasting = scope.launch {
            for (step in 0 until kotlin.math.abs(count)) {
                if (viewport.selection != null) break
                notches(Integer.signum(count))
                delay(TermScroll.coastDelayMs(step))
            }
        }
    }

    /** The system's text menu beside the selection, clear of its handles. */
    fun showMenu() {
        if (viewport.selection == null) return
        val handles = viewport.handles() ?: return
        val bounds = handles.bounds
        val topLeft = viewport.view(bounds.left, bounds.top)
        val bottomRight = viewport.view(bounds.right, bounds.bottom)
        val root = coordinates?.takeIf { it.isAttached } ?: return
        val rect = Rect(root.localToRoot(topLeft), root.localToRoot(bottomRight))
        toolbar.showMenu(
            rect = rect,
            onCopyRequested = {
                // What is highlighted now: output may have moved the selection since the menu opened.
                viewport.selectedText()?.let(actions.copy)
                viewport.selection = null
                toolbar.hide()
            },
            onPasteRequested = {
                actions.paste()
                viewport.selection = null
                toolbar.hide()
            },
            onCutRequested = null,
            onSelectAllRequested = {
                viewport.selection = viewport.selecting()?.everything
                showMenu()
            },
        )
    }

    companion object {
        const val DOUBLE_TAP_MS = 280L
    }
}
