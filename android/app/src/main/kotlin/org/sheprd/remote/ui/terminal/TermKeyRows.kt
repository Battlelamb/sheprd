package org.sheprd.remote.ui.terminal

import android.view.HapticFeedbackConstants
import androidx.compose.foundation.background
import androidx.compose.foundation.gestures.awaitEachGesture
import androidx.compose.foundation.gestures.awaitFirstDown
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.Mic
import androidx.compose.material.icons.filled.StopCircle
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
import androidx.compose.ui.draw.drawBehind
import androidx.compose.ui.geometry.CornerRadius
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.layout.Layout
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.platform.LocalView
import androidx.compose.ui.unit.Constraints
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.onClick
import androidx.compose.ui.semantics.role
import androidx.compose.ui.semantics.selected
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.semantics.stateDescription
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextDecoration
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import kotlinx.coroutines.coroutineScope
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import org.sheprd.remote.ui.design.TermJoystickKey
import org.sheprd.remote.ui.design.TermKeyLook
import org.sheprd.remote.ui.design.Tokens
import org.sheprd.remote.ui.theme.SheprdColors
import org.sheprd.terminal.TermKeySpec
import org.sheprd.terminal.TermKeysLayout
import org.sheprd.terminal.TermModifierTaps

private val KeyMinWidth = 24.dp

/** Dictation into the terminal, as the key row's microphone drives it. */
internal class TermDictationState(
    val active: Boolean,
    val listening: Boolean,
    val finishing: Boolean,
    val toggle: () -> Unit,
)

/**
 * The terminal's two key rows (iOS `TermKeyRows`): ctrl, alt, and shift,
 * then the person's keys from Settings, ^C in red, dictation, and the
 * keyboard toggle. What an input method composes takes the top row's place,
 * so it covers no terminal line and the terminal keeps its size.
 */
@Composable
internal fun TermKeyRows(
    typing: TermTyping,
    layout: TermKeysLayout,
    keyboardShown: Boolean,
    dictation: TermDictationState,
    haptics: Boolean,
    onKeyboard: () -> Unit,
) {
    val view = LocalView.current
    fun tick() {
        if (haptics) view.performHapticFeedback(HapticFeedbackConstants.KEYBOARD_TAP)
    }
    fun turn() {
        if (haptics) view.performHapticFeedback(HapticFeedbackConstants.CLOCK_TICK)
    }
    Column(
        modifier = Modifier
            .fillMaxWidth()
            .background(SheprdColors.TerminalSurface)
            .padding(horizontal = Tokens.Space.m, vertical = Tokens.Space.s),
        verticalArrangement = Arrangement.spacedBy(Tokens.Space.s),
    ) {
        if (typing.composing.isEmpty()) {
            KeyRow {
                val held = typing.modifiers
                ModifierKey("ctrl", held.ctrl, held.ctrlLocked) { tick(); typing.tap(TermModifierTaps.Key.CTRL) }
                ModifierKey("alt", held.alt, held.altLocked) { tick(); typing.tap(TermModifierTaps.Key.ALT) }
                ModifierKey("shift", held.shift) { tick(); typing.tap(TermModifierTaps.Key.SHIFT) }
                layout.top.forEach { TermKey(it, typing, keyboardShown, dictation, onKeyboard, ::turn, ::tick) }
            }
        } else {
            TypedLine(typing.composing, label = "Composing", minHeight = TermKeyLook.height)
        }
        KeyRow {
            layout.bottom.forEach { TermKey(it, typing, keyboardShown, dictation, onKeyboard, ::turn, ::tick) }
        }
    }
}

/**
 * One key row: its keys share the row's width when they all fit at their
 * own width, as a keyboard's do, and scroll sideways when they do not.
 */
@Composable
private fun KeyRow(keys: @Composable () -> Unit) {
    BoxWithConstraints(Modifier.fillMaxWidth()) {
        val room = constraints.maxWidth
        val gap = with(LocalDensity.current) { Tokens.Space.s.roundToPx() }
        Layout(content = keys, modifier = Modifier.horizontalScroll(rememberScrollState())) { measurables, constraints ->
            val natural = measurables.map { it.maxIntrinsicWidth(constraints.maxHeight) }
            val total = natural.sum() + gap * (natural.size - 1).coerceAtLeast(0)
            val extra = if (total < room && natural.isNotEmpty()) (room - total) / natural.size else 0
            val placeables = measurables.mapIndexed { index, key ->
                key.measure(Constraints.fixedWidth(natural[index] + extra).copy(minHeight = 0, maxHeight = constraints.maxHeight))
            }
            val height = placeables.maxOfOrNull { it.height } ?: 0
            val width = placeables.sumOf { it.width } + gap * (placeables.size - 1).coerceAtLeast(0)
            layout(width, height) {
                var x = 0
                placeables.forEach {
                    it.place(x, (height - it.height) / 2)
                    x += it.width + gap
                }
            }
        }
    }
}

@Composable
private fun TermKey(
    spec: TermKeySpec,
    typing: TermTyping,
    keyboardShown: Boolean,
    dictation: TermDictationState,
    onKeyboard: () -> Unit,
    turn: () -> Unit,
    tick: () -> Unit,
) {
    when {
        spec.isKeyboard -> KeyCap(
            label = if (keyboardShown) "⌨↓" else "⌨",
            spoken = if (keyboardShown) "Hide keyboard" else "Show keyboard",
            repeats = false,
        ) { tick(); onKeyboard() }
        spec.isJoystick -> TermJoystickKey(onArrow = typing::steer, onTurn = turn)
        spec.isDictation -> DictationKey(dictation) { tick(); dictation.toggle() }
        else -> KeyCap(
            label = spec.label,
            spoken = spec.spoken,
            tint = if (spec.key == "ctrl+c") SheprdColors.StatusBlocked else null,
            repeats = spec.repeats,
        ) {
            tick()
            typing.press(spec.key)
        }
    }
}

@Composable
internal fun ModifierKey(label: String, held: Boolean, locked: Boolean = false, toggle: () -> Unit) {
    KeyCap(label = label, spoken = label, held = held, locked = locked, modifier = true, repeats = false, action = toggle)
}

@Composable
private fun DictationKey(dictation: TermDictationState, action: () -> Unit) {
    val spoken = if (dictation.active) "Stop dictating" else "Dictate"
    KeyFace(spoken = spoken, enabled = !dictation.finishing, repeats = false, action = action) {
        Icon(
            imageVector = if (dictation.active) Icons.Filled.StopCircle else Icons.Filled.Mic,
            contentDescription = null,
            tint = if (dictation.active) SheprdColors.StatusBlocked else SheprdColors.TerminalForeground,
            modifier = Modifier.padding(Tokens.Space.xxs),
        )
    }
}

@Composable
private fun KeyCap(
    label: String,
    spoken: String,
    tint: Color? = null,
    held: Boolean = false,
    /** Held for every key: a short line under the label says so. */
    locked: Boolean = false,
    modifier: Boolean = false,
    repeats: Boolean,
    action: () -> Unit,
) {
    KeyFace(spoken = spoken, held = held, locked = locked, repeats = repeats, action = action) {
        Text(
            text = label,
            maxLines = 1,
            color = if (held) MaterialTheme.colorScheme.onPrimary else tint ?: SheprdColors.TerminalForeground,
            style = MaterialTheme.typography.labelLarge.copy(
                fontFamily = FontFamily.Monospace,
                fontWeight = if (modifier) FontWeight.SemiBold else FontWeight.Medium,
            ),
        )
    }
}

/**
 * A key's face: pressed at once for feedback, acting when lifted, or held
 * down, repeating as a keyboard's key does. A drag scrolls the row instead.
 */
@Composable
private fun KeyFace(
    spoken: String,
    held: Boolean = false,
    locked: Boolean = false,
    enabled: Boolean = true,
    repeats: Boolean,
    action: () -> Unit,
    content: @Composable () -> Unit,
) {
    var pressed by remember { mutableStateOf(false) }
    val act by rememberUpdatedState(action)
    val fill = when {
        held -> MaterialTheme.colorScheme.primary
        pressed -> TermKeyLook.fill.copy(alpha = 0.55f)
        else -> TermKeyLook.fill
    }
    Box(
        contentAlignment = Alignment.Center,
        modifier = Modifier
            .widthIn(min = KeyMinWidth)
            .heightIn(min = TermKeyLook.height)
            .clip(RoundedCornerShape(Tokens.Radius.xs))
            .background(if (enabled) fill else fill.copy(alpha = 0.4f))
            .then(if (locked) Modifier.lockMark(MaterialTheme.colorScheme.onPrimary) else Modifier)
            .semantics {
                role = Role.Button
                contentDescription = spoken
                selected = held
                if (locked) stateDescription = "locked"
                onClick { act(); true }
            }
            .pointerInput(enabled, repeats) {
                if (!enabled) return@pointerInput
                val hold = viewConfiguration.longPressTimeoutMillis
                val slop = viewConfiguration.touchSlop
                coroutineScope {
                    val keys = this
                    this@pointerInput.awaitEachGesture {
                        val down = awaitFirstDown()
                        pressed = true
                        var repeated = false
                        var moved = false
                        val repeater = if (repeats) {
                            keys.launch {
                                delay(hold)
                                repeated = true
                                while (true) {
                                    act()
                                    delay(REPEAT_MS)
                                }
                            }
                        } else {
                            null
                        }
                        while (true) {
                            val change = awaitPointerEvent().changes.firstOrNull { it.id == down.id } ?: break
                            if (!change.pressed) break
                            if ((change.position - down.position).getDistance() > slop) {
                                moved = true
                                break
                            }
                        }
                        repeater?.cancel()
                        pressed = false
                        if (!moved && !repeated) act()
                    }
                }
            }
            .padding(horizontal = Tokens.Space.xs),
    ) { content() }
}

private const val REPEAT_MS = 60L

/** The short line near the bottom of a locked key, in its label's color. */
private fun Modifier.lockMark(ink: Color): Modifier = drawBehind {
    val line = Size(TermKeyLook.lockWidth.toPx(), TermKeyLook.lockHeight.toPx())
    drawRoundRect(
        color = ink,
        topLeft = Offset((size.width - line.width) / 2, size.height - line.height - Tokens.Space.xxs.toPx()),
        size = line,
        cornerRadius = CornerRadius(line.height / 2),
    )
}

/**
 * What was typed but is not on the screen yet, or what an input method
 * composes: its end, dotted, as the terminal never draws text (iOS
 * `TermEchoStrip`).
 */
@Composable
internal fun TypedLine(text: String, label: String, minHeight: androidx.compose.ui.unit.Dp = 0.dp) {
    Row(
        verticalAlignment = Alignment.CenterVertically,
        modifier = Modifier
            .fillMaxWidth()
            .heightIn(min = minHeight)
            .background(SheprdColors.TerminalSurface)
            .padding(horizontal = Tokens.Space.l, vertical = Tokens.Space.s)
            .semantics { contentDescription = "$label: $text" },
    ) {
        Text(
            // The end matters: the head is dropped, as the line grows past the width.
            text = text,
            maxLines = 1,
            overflow = TextOverflow.StartEllipsis,
            color = SheprdColors.TerminalForeground.copy(alpha = 0.7f),
            style = MaterialTheme.typography.bodySmall.copy(fontFamily = FontFamily.Monospace, textDecoration = TextDecoration.Underline),
            modifier = Modifier.weight(1f, fill = false),
        )
        Text("▏", color = MaterialTheme.colorScheme.primary, style = MaterialTheme.typography.bodySmall)
    }
}

/** A notice over the terminal's last lines: an upload under way, or why something failed. */
@Composable
internal fun TermNotice(text: String, warning: Boolean) {
    Text(
        text = text,
        color = if (warning) SheprdColors.StatusWorking else SheprdColors.TerminalForeground.copy(alpha = 0.7f),
        style = MaterialTheme.typography.bodySmall,
        modifier = Modifier
            .fillMaxWidth()
            .background(SheprdColors.TerminalSurface)
            .padding(Tokens.Space.s),
    )
}
