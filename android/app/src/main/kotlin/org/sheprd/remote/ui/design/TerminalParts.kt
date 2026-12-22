package org.sheprd.remote.ui.design

import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.gestures.awaitEachGesture
import androidx.compose.foundation.gestures.awaitFirstDown
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.selection.selectable
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.rounded.ArrowForward
import androidx.compose.material.icons.rounded.ArrowDownward
import androidx.compose.material.icons.rounded.ArrowUpward
import androidx.compose.material.icons.rounded.CheckCircle
import androidx.compose.material.icons.rounded.OpenWith
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.draw.rotate
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.semantics.CustomAccessibilityAction
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.clearAndSetSemantics
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.customActions
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.SpanStyle
import androidx.compose.ui.text.buildAnnotatedString
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.text.withStyle
import androidx.compose.ui.unit.dp
import kotlinx.coroutines.channels.Channel
import kotlinx.coroutines.coroutineScope
import kotlinx.coroutines.launch
import kotlinx.coroutines.withTimeoutOrNull
import org.sheprd.remote.ui.theme.SheprdColors
import org.sheprd.terminal.TermJoystick
import org.sheprd.terminal.TermTheme

/** What the terminal's key caps share: they stay dark, as the bars around a terminal do. */
internal object TermKeyLook {
    val fill = Color(0xFF262D3B)
    val height = 34.dp

    /** The mark under a locked key's label. */
    val lockWidth = 16.dp
    val lockHeight = 3.dp
}

/** A terminal theme's 0xRRGGBB color. */
internal fun termColor(rgb: Int): Color = Color(0xFF000000L or rgb.toLong())

/**
 * The arrow joystick on the terminal's key rows: dragging from it sends the
 * arrow that way and repeats, faster further out, while the key shows the
 * direction. A tap does nothing. Screen readers get the four arrows as
 * actions. [onTurn] hears each change of direction, for its haptic.
 */
@Composable
internal fun TermJoystickKey(
    onArrow: (TermJoystick.Direction) -> Unit,
    modifier: Modifier = Modifier,
    /** A direction to show at rest, for the catalog. */
    resting: TermJoystick.Direction? = null,
    onTurn: () -> Unit = {},
) {
    var pointing by remember { mutableStateOf<TermJoystick.Direction?>(null) }
    var pressed by remember { mutableStateOf(false) }
    val arrow by rememberUpdatedState(onArrow)
    val turned by rememberUpdatedState(onTurn)
    val shown = pointing ?: resting
    Box(
        contentAlignment = Alignment.Center,
        modifier = modifier
            .widthIn(min = Tokens.Size.tapTargetIOS)
            .heightIn(min = TermKeyLook.height)
            .clip(CircleShape)
            .background(
                when {
                    shown != null -> MaterialTheme.colorScheme.primary
                    pressed -> TermKeyLook.fill.copy(alpha = 0.55f)
                    else -> TermKeyLook.fill
                },
            )
            .semantics {
                contentDescription = "Arrow joystick"
                customActions = TermJoystick.Direction.entries.map { way ->
                    CustomAccessibilityAction(way.spoken) { arrow(way); true }
                }
            }
            .pointerInput(Unit) {
                coroutineScope {
                    val repeats = this
                    val moves = Channel<Unit>(Channel.CONFLATED)
                    this@pointerInput.awaitEachGesture {
                        // Taken from the start, so the key row never scrolls under the drag.
                        val down = awaitFirstDown().also { it.consume() }
                        val joystick = TermJoystick()
                        pressed = true
                        val sender = repeats.launch { joystick.send(moves) { arrow(it) } }
                        try {
                            while (true) {
                                val change = awaitPointerEvent().changes.firstOrNull { it.id == down.id } ?: break
                                if (!change.pressed) break
                                val moved = change.position - down.position
                                if (joystick.drag(moved.x / density, moved.y / density)) turned()
                                pointing = joystick.direction
                                change.consume()
                                moves.trySend(Unit)
                            }
                        } finally {
                            sender.cancel()
                            pointing = null
                            pressed = false
                        }
                    }
                }
            },
    ) {
        Icon(
            imageVector = when (shown) {
                null -> Icons.Rounded.OpenWith
                TermJoystick.Direction.UP -> Icons.Rounded.ArrowUpward
                TermJoystick.Direction.DOWN -> Icons.Rounded.ArrowDownward
                else -> Icons.AutoMirrored.Rounded.ArrowForward
            },
            contentDescription = null,
            tint = if (shown != null) MaterialTheme.colorScheme.onPrimary else SheprdColors.TerminalForeground,
            modifier = Modifier.size(Tokens.Icon.md).rotate(if (shown == TermJoystick.Direction.LEFT) 180f else 0f),
        )
    }
}

/** Hands [arrow] each arrow when it is due, until cancelled; [moves] tells that the finger moved. */
private suspend fun TermJoystick.send(moves: Channel<Unit>, arrow: (TermJoystick.Direction) -> Unit) {
    while (true) {
        val wait = waitMs(clock())
        if (wait == null) moves.receive() else if (wait > 0) withTimeoutOrNull(wait) { moves.receive() }
        take(clock())?.let(arrow)
    }
}

private val TermJoystick.Direction.spoken: String
    get() = when (this) {
        TermJoystick.Direction.UP -> "Up"
        TermJoystick.Direction.DOWN -> "Down"
        TermJoystick.Direction.LEFT -> "Left"
        TermJoystick.Direction.RIGHT -> "Right"
    }

private fun clock(): Long = android.os.SystemClock.uptimeMillis()

/** The terminal's size while a pinch changes it: `52 × 38 · 12 pt`, at the top of the terminal. */
@Composable
internal fun TermSizePill(columns: Int, rows: Int, points: Int, modifier: Modifier = Modifier) {
    Text(
        text = "$columns × $rows · $points pt",
        maxLines = 1,
        color = SheprdColors.TerminalForeground,
        style = MaterialTheme.typography.labelMedium.copy(fontFamily = FontFamily.Monospace, fontWeight = FontWeight.SemiBold),
        modifier = modifier
            .clip(CircleShape)
            .background(TermKeyLook.fill)
            .padding(horizontal = Tokens.Space.l, vertical = Tokens.Space.s)
            .semantics { contentDescription = "$columns columns, $rows rows, $points points" },
    )
}

/** Which of a tab's panes is shown, as dots over the terminal in [ink], a color that reads on it. */
@Composable
internal fun TermPaneDots(count: Int, current: Int, ink: Color, modifier: Modifier = Modifier) {
    Row(
        horizontalArrangement = Arrangement.spacedBy(Tokens.Space.s),
        modifier = modifier
            .padding(Tokens.Space.m)
            .clearAndSetSemantics { contentDescription = "Pane ${current + 1} of $count" },
    ) {
        repeat(count) { index ->
            Box(Modifier.size(Tokens.Size.unreadDot).clip(CircleShape).background(if (index == current) ink else ink.copy(alpha = 0.35f)))
        }
    }
}

/** A terminal theme to choose: its name and two lines of a terminal in its own colors, outlined and checked when chosen. */
@Composable
internal fun TermThemeCard(
    theme: TermTheme,
    selected: Boolean,
    onClick: () -> Unit,
    modifier: Modifier = Modifier,
    font: FontFamily = FontFamily.Monospace,
) {
    val ink = termColor(theme.foreground)
    val outline = if (selected) MaterialTheme.colorScheme.primary else Color.Transparent
    Box(
        modifier
            .border(2.dp, outline, RoundedCornerShape(Tokens.Radius.md))
            .padding(Tokens.Space.xs)
            .clip(RoundedCornerShape(Tokens.Radius.sm))
            .background(termColor(theme.background))
            .border(1.dp, MaterialTheme.colorScheme.outlineVariant, RoundedCornerShape(Tokens.Radius.sm))
            .selectable(selected = selected, role = Role.RadioButton, onClick = onClick)
            .fillMaxWidth()
            .padding(Tokens.Space.l),
    ) {
        Column(verticalArrangement = Arrangement.spacedBy(Tokens.Space.xxs)) {
            val line = MaterialTheme.typography.labelMedium.copy(fontFamily = font)
            Text(
                theme.name,
                color = ink,
                style = line.copy(fontWeight = FontWeight.Bold),
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
                modifier = Modifier.padding(end = Tokens.Icon.md),
            )
            Text(
                buildAnnotatedString {
                    withStyle(SpanStyle(color = termColor(theme.palette[2]))) { append("~/app") }
                    append(" ")
                    withStyle(SpanStyle(color = termColor(theme.palette[4]))) { append("main") }
                },
                color = ink,
                style = line,
                maxLines = 1,
                modifier = Modifier.clearAndSetSemantics {},
            )
            Text("$ cargo test", color = ink, style = line, maxLines = 1, modifier = Modifier.clearAndSetSemantics {})
        }
        if (selected) {
            Icon(
                Icons.Rounded.CheckCircle,
                contentDescription = null,
                tint = ink,
                modifier = Modifier.align(Alignment.TopEnd).size(Tokens.Icon.sm),
            )
        }
    }
}
