package org.sheprd.remote.ui.terminal

import androidx.compose.animation.AnimatedVisibility
import androidx.compose.animation.core.animate
import androidx.compose.animation.core.tween
import androidx.compose.animation.fadeIn
import androidx.compose.animation.fadeOut
import androidx.compose.foundation.gestures.awaitEachGesture
import androidx.compose.foundation.gestures.awaitFirstDown
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.systemGestures
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.SideEffect
import androidx.compose.runtime.Stable
import androidx.compose.runtime.derivedStateOf
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableFloatStateOf
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.drawBehind
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.drawscope.DrawScope
import androidx.compose.ui.graphics.drawscope.drawIntoCanvas
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.graphics.nativeCanvas
import androidx.compose.ui.input.pointer.AwaitPointerEventScope
import androidx.compose.ui.input.pointer.PointerId
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.input.pointer.util.VelocityTracker
import androidx.compose.ui.layout.LayoutCoordinates
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.platform.LocalLayoutDirection
import androidx.compose.ui.platform.LocalView
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Job
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import org.sheprd.remote.ui.design.TermPaneDots
import org.sheprd.remote.ui.design.Tokens
import org.sheprd.remote.ui.design.rememberReduceMotion
import org.sheprd.terminal.TermStop
import org.sheprd.terminal.TermSwipe

/**
 * The sideways swipe from one pane to the next ([TermSwipe]): the terminal
 * follows the finger with its neighbor beside it, and goes there past a
 * quarter of the width or on a fling, else springs back. One per terminal
 * shown, so the next one starts at rest.
 */
@Stable
internal class TermPager(private val scope: CoroutineScope) {
    /** How far the terminal is pushed sideways, in pixels. */
    var offset by mutableFloatStateOf(0f)
        private set

    /** The step letting go now would make, or 0. */
    var aim by mutableIntStateOf(0)
        private set

    /** A finger drags, or the terminal slides. */
    var moving by mutableStateOf(false)
        private set

    /** Which neighbor shows beside the terminal: 1 the next, -1 the one before, 0 neither. */
    val beside: Int by derivedStateOf { TermSwipe.step(offset) }

    /** Where the terminal is, for the screen's edges. */
    var coordinates: LayoutCoordinates? = null

    var neighbor: (step: Int) -> TermStop? = { null }

    /** Typed input still waits for the computer: leaving would lose it. */
    var holdsInput: () -> Boolean = { false }
    var go: (TermStop) -> Unit = {}

    /** Remove animations is on: nothing slides. */
    var still = false
    var density = 1f
    var windowWidth = 0f
    var leftInset = 0f
    var rightInset = 0f

    private var sliding: Job? = null
    private var leaving = false

    /** Whether a touch that began at [start] and moved by [moved] swipes to another pane. */
    fun takes(start: Offset, moved: Offset): Boolean {
        if (leaving || !TermSwipe.isSideways(moved.x, moved.y)) return false
        val x = coordinates?.takeIf { it.isAttached }?.localToWindow(start)?.x ?: start.x
        return TermSwipe.isClearOfEdges(x / density, windowWidth / density, leftInset / density, rightInset / density)
    }

    /** Follows the finger until it lifts. Returns true when a second one landed, which ends the swipe. */
    suspend fun AwaitPointerEventScope.follow(id: PointerId, start: Offset): Boolean {
        sliding?.cancel()
        moving = true
        val velocity = VelocityTracker()
        val width = size.width.toFloat()
        var moved = 0f
        while (true) {
            val event = awaitPointerEvent()
            val change = event.changes.firstOrNull { it.id == id }
            val second = event.changes.count { it.pressed } > 1
            // Taken away, as by a system gesture, it arrives as a lift already consumed.
            if (second || change == null || (!change.pressed && change.isConsumed)) {
                settle()
                return second
            }
            if (!change.pressed) break
            change.consume()
            velocity.addPosition(change.uptimeMillis, change.position)
            moved = change.position.x - start.x
            val open = target(moved) != null
            aim = if (open && TermSwipe.commits(moved / density, 0f, width / density)) TermSwipe.step(moved) else 0
            if (!still) offset = if (open) moved else moved * TermSwipe.RESISTANCE
        }
        val stop = target(moved)
        if (stop != null && TermSwipe.commits(moved / density, velocity.calculateVelocity().x / density, width / density)) {
            leave(stop, TermSwipe.step(moved), width)
        } else {
            settle()
        }
        return false
    }

    private fun target(moved: Float): TermStop? = if (holdsInput()) null else neighbor(TermSwipe.step(moved))

    private fun leave(stop: TermStop, step: Int, width: Float) {
        leaving = true
        aim = step
        if (still) {
            go(stop)
            return
        }
        // It stays there until the other terminal takes the screen.
        sliding = scope.launch {
            slide(-step * width)
            if (holdsInput()) {
                // The link dropped during the slide: what was typed now waits here.
                leaving = false
                settle()
            } else {
                go(stop)
            }
        }
    }

    private fun settle() {
        aim = 0
        sliding = scope.launch {
            slide(0f)
            moving = false
        }
    }

    private suspend fun slide(to: Float) {
        if (offset == to) return
        animate(offset, to, animationSpec = tween(Tokens.Motion.quickMillis, easing = Tokens.Easing.standard)) { value, _ -> offset = value }
    }
}

@Composable
internal fun rememberTermPager(
    key: Any,
    neighbor: (step: Int) -> TermStop?,
    holdsInput: () -> Boolean,
    go: (TermStop) -> Unit,
): TermPager {
    val scope = rememberCoroutineScope()
    val pager = remember(key) { TermPager(scope) }
    val view = LocalView.current
    val density = LocalDensity.current
    val direction = LocalLayoutDirection.current
    val insets = WindowInsets.systemGestures
    val left = insets.getLeft(density, direction).toFloat()
    val right = insets.getRight(density, direction).toFloat()
    val still = rememberReduceMotion()
    SideEffect {
        pager.neighbor = neighbor
        pager.holdsInput = holdsInput
        pager.go = go
        pager.still = still
        pager.density = density.density
        pager.windowWidth = view.rootView.width.toFloat()
        pager.leftInset = left
        pager.rightInset = right
    }
    return pager
}

/** Swipes to another pane from a terminal with nothing to draw yet, which has no other gesture. */
internal fun Modifier.swipesPanes(pager: TermPager): Modifier = pointerInput(pager) {
    awaitEachGesture {
        val down = awaitFirstDown(requireUnconsumed = false)
        while (true) {
            val event = awaitPointerEvent()
            val change = event.changes.firstOrNull { it.id == down.id } ?: break
            if (!change.pressed || change.isConsumed || event.changes.count { it.pressed } > 1) break
            val moved = change.position - down.position
            if (moved.getDistance() <= viewConfiguration.touchSlop) continue
            if (pager.takes(down.position, moved)) with(pager) { follow(down.id, down.position) }
            break
        }
    }
}.slidesWith(pager)

/** Moves what it draws with the swipe, but not where touches are read. */
internal fun Modifier.slidesWith(pager: TermPager): Modifier = graphicsLayer { translationX = pager.offset }

/** The neighbor a swipe brings in: its last screen, or [waiting] when this phone has none. */
@Composable
internal fun TermNeighbor(pager: TermPager, step: Int, viewport: TermViewport, waiting: @Composable () -> Unit) {
    Box(Modifier.fillMaxSize().graphicsLayer { translationX = pager.offset + step * size.width }) {
        if (viewport.screen == null) waiting() else Box(Modifier.fillMaxSize().drawBehind { drawTerminal(viewport, Color.Transparent) })
    }
}

internal fun DrawScope.drawTerminal(viewport: TermViewport, accent: Color) {
    val frame = viewport.frame() ?: return
    val selection = viewport.selection
    val selecting = viewport.selecting()
    drawIntoCanvas { canvas ->
        canvas.nativeCanvas.drawTermGrid(
            frame = frame,
            font = viewport.font,
            selection = selection,
            highlighted = { row -> selection?.let { selecting?.highlighted(it, row) } },
            handles = viewport.handles(),
            accent = accent,
        )
    }
}

/** The tab's panes as dots, when there are several: while a swipe moves, and for a moment after the terminal opens or changes. */
@Composable
internal fun TermPagerDots(pager: TermPager, count: Int, current: Int, ink: Color) {
    var shown by remember { mutableStateOf(true) }
    LaunchedEffect(pager, pager.moving, count) {
        shown = true
        if (pager.moving) return@LaunchedEffect
        delay(DOTS_MS)
        shown = false
    }
    val still = rememberReduceMotion()
    AnimatedVisibility(
        visible = shown && count > 1 && current >= 0,
        enter = fadeIn(tween(if (still) 0 else Tokens.Motion.leaveMillis)),
        exit = fadeOut(tween(if (still) 0 else Tokens.Motion.quickMillis)),
    ) {
        TermPaneDots(count, (current + pager.aim).takeIf { it in 0 until count } ?: current, ink)
    }
}

/** How long the dots stay once nothing moves. */
private const val DOTS_MS = 1_500L
