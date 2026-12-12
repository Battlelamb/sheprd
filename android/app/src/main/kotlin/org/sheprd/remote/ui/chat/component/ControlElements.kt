package org.sheprd.remote.ui.chat.component

import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.IntrinsicSize
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.selection.selectable
import androidx.compose.foundation.selection.selectableGroup
import androidx.compose.foundation.text.BasicTextField
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.rounded.Add
import androidx.compose.material.icons.rounded.Check
import androidx.compose.material.icons.rounded.KeyboardArrowDown
import androidx.compose.material.icons.rounded.Remove
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Slider
import androidx.compose.material3.SliderDefaults
import androidx.compose.material3.Text
import androidx.compose.material3.VerticalDivider
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.key
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.draw.drawBehind
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.clearAndSetSemantics
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.semantics.stateDescription
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import java.math.BigDecimal
import kotlin.math.pow
import kotlin.math.round
import kotlinx.serialization.json.JsonPrimitive
import org.sheprd.luau.Look
import org.sheprd.luau.Node
import org.sheprd.luau.TextScale
import org.sheprd.luau.changed
import org.sheprd.remote.ui.design.Tokens

/** Bytes a field sends; the kit refuses a longer value. */
private const val MAX_INPUT = 2048

/** The control's value for [id]: what the person last set, until the component chooses another. */
@Composable
private fun <T : Any> field(id: String, drawn: T): Field<T> {
    val slot = LocalComponentActions.current.slot
    val field = slot.field(id, drawn)
    LaunchedEffect(field, drawn, slot.busy, slot.answers) { field.drew(drawn, slot.busy) }
    return field
}

@Composable
private fun Label(text: String, modifier: Modifier = Modifier) {
    Text(text, style = TextScale.SMALL.style, color = MaterialTheme.colorScheme.onSurfaceVariant, modifier = modifier)
}

/** A control under its label, when it has one. */
@Composable
private fun Labelled(label: String?, content: @Composable () -> Unit) {
    if (label == null) {
        content()
        return
    }
    Column(verticalArrangement = Arrangement.spacedBy(Tokens.Space.xxs)) {
        // The control says it.
        Label(label, Modifier.clearAndSetSemantics {})
        content()
    }
}

/** The box fields and selects share: a line under it when quiet, else a border. */
@Composable
private fun Modifier.face(): Modifier {
    val line = MaterialTheme.colorScheme.outline
    val look = LocalLook.current
    val shape = lookShape(Tokens.Radius.sm)
    return heightIn(min = Tokens.Size.tapTargetAndroid).then(
        if (look == Look.QUIET) {
            Modifier.drawBehind { drawRect(line, Offset(0f, size.height - 1.dp.toPx()), Size(size.width, 1.dp.toPx())) }
        } else {
            Modifier
                .clip(shape)
                .background(MaterialTheme.colorScheme.surface)
                .border(1.dp, line, shape)
                .padding(horizontal = Tokens.Space.l)
        },
    )
}

@Composable
internal fun InputElement(input: Node.Input) {
    val actions = LocalComponentActions.current
    val drawn = input.value
    val field = if (drawn == null) actions.slot.field(input.id, "") else field(input.id, drawn)
    val text = TextScale.NORMAL.style
    BasicTextField(
        value = field.value,
        onValueChange = { typed ->
            val kept = bounded(typed)
            if (kept != field.value) {
                field.change(kept)
                actions.send(changed(input.id, JsonPrimitive(kept)))
            }
        },
        singleLine = true,
        textStyle = text.copy(color = MaterialTheme.colorScheme.onSurface),
        cursorBrush = SolidColor(MaterialTheme.colorScheme.primary),
        modifier = Modifier.fillMaxWidth(),
        // Its label and placeholder are the field's own words, so TalkBack says them with it.
        decorationBox = { inner ->
            Column(verticalArrangement = Arrangement.spacedBy(Tokens.Space.xxs)) {
                input.label?.let { Label(it) }
                Box(Modifier.fillMaxWidth().face(), contentAlignment = Alignment.CenterStart) {
                    if (field.value.isEmpty()) {
                        Text(input.placeholder, style = text, color = MaterialTheme.colorScheme.onSurfaceVariant, maxLines = 1, overflow = TextOverflow.Ellipsis)
                    }
                    inner()
                }
            }
        },
    )
}

/** What of [typed] a field keeps: one line of plain text within [MAX_INPUT]. */
internal fun bounded(typed: String): String = buildString {
    var bytes = 0
    for (point in typed.codePoints().toArray()) {
        if (Character.isISOControl(point) || Character.getType(point) == Character.FORMAT.toInt() && point != ZWJ) continue
        bytes += Character.toString(point).toByteArray().size
        if (bytes > MAX_INPUT) break
        appendCodePoint(point)
    }
}

/** Joins the parts of one emoji. */
private const val ZWJ = 0x200D

@Composable
internal fun SelectElement(select: Node.Select) {
    val actions = LocalComponentActions.current
    val field = field(select.id, select.value)
    var open by remember { mutableStateOf(false) }
    Labelled(select.label) {
        Box {
            Row(
                Modifier
                    .clip(lookShape(if (LocalLook.current == Look.QUIET) 0.dp else Tokens.Radius.sm))
                    .clickable(onClickLabel = "Choose", role = Role.DropdownList) { open = true }
                    .semantics(mergeDescendants = true) {
                        select.label?.let { contentDescription = it }
                        stateDescription = field.value
                    }
                    .face(),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(Tokens.Space.xs),
            ) {
                Text(
                    field.value,
                    style = TextScale.NORMAL.style,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                    modifier = Modifier.weight(1f, fill = false).clearAndSetSemantics {},
                )
                Icon(
                    Icons.Rounded.KeyboardArrowDown,
                    contentDescription = null,
                    tint = MaterialTheme.colorScheme.onSurfaceVariant,
                    modifier = Modifier.size(Tokens.Icon.sm),
                )
            }
            DropdownMenu(expanded = open, onDismissRequest = { open = false }) {
                select.options.forEachIndexed { index, option ->
                    key(index) {
                        DropdownMenuItem(
                            text = { Text(option, style = MaterialTheme.typography.bodyMedium) },
                            trailingIcon = if (option == field.value) {
                                { Icon(Icons.Rounded.Check, contentDescription = "Chosen", modifier = Modifier.size(Tokens.Icon.md)) }
                            } else {
                                null
                            },
                            onClick = {
                                open = false
                                field.change(option)
                                actions.send(changed(select.id, JsonPrimitive(option)))
                            },
                        )
                    }
                }
            }
        }
    }
}

/** One of a few options at once; more than fit scroll sideways. */
@Composable
internal fun TabsElement(tabs: Node.Tabs) {
    val actions = LocalComponentActions.current
    val look = LocalLook.current
    val field = field(tabs.id, tabs.value)
    val line = lineColor
    val bar = when (look) {
        Look.QUIET -> Modifier.fillMaxWidth().drawBehind { drawRect(line, Offset(0f, size.height - 1.dp.toPx()), Size(size.width, 1.dp.toPx())) }
        Look.CARD, Look.TILES -> Modifier.clip(lookShape(Tokens.Radius.sm)).background(wash(0.08f))
        Look.INSTRUMENT -> Modifier.border(1.dp, line)
    }
    Labelled(tabs.label) {
        Row(bar.horizontalScroll(rememberScrollState()).height(IntrinsicSize.Min).selectableGroup()) {
            tabs.options.forEachIndexed { index, option ->
                key(index) {
                    val on = option == field.value
                    if (look == Look.INSTRUMENT && index > 0) VerticalDivider(color = line)
                    Tab(option, on) {
                        field.change(option)
                        actions.send(changed(tabs.id, JsonPrimitive(option)))
                    }
                }
            }
        }
    }
}

@Composable
private fun Tab(text: String, on: Boolean, onClick: () -> Unit) {
    val look = LocalLook.current
    val accent = MaterialTheme.colorScheme.primary
    val chosen = when {
        !on -> Modifier
        look == Look.QUIET -> Modifier.drawBehind { drawRect(accent, Offset(0f, size.height - 2.dp.toPx()), Size(size.width, 2.dp.toPx())) }
        look == Look.INSTRUMENT -> Modifier.background(accent.copy(alpha = Tokens.Opacity.tint))
        else -> Modifier
    }
    val raised = look == Look.CARD || look == Look.TILES
    val face = if (raised && on) Modifier.background(MaterialTheme.colorScheme.surface, lookShape(Tokens.Radius.xs)) else Modifier
    Box(
        Modifier
            .selectable(selected = on, role = Role.Tab, onClick = onClick)
            .then(chosen)
            .heightIn(min = Tokens.Size.tapTargetAndroid)
            .padding(if (raised) Tokens.Space.xs else 0.dp),
        contentAlignment = Alignment.Center,
    ) {
        Box(
            face
                .heightIn(min = if (raised) Tokens.Size.tapTargetAndroid - Tokens.Space.m else 0.dp)
                .padding(horizontal = Tokens.Space.l),
            contentAlignment = Alignment.Center,
        ) {
            Text(
                text,
                style = TextScale.NORMAL.style,
                fontWeight = if (on) FontWeight.SemiBold else null,
                color = if (on) MaterialTheme.colorScheme.onSurface else MaterialTheme.colorScheme.onSurfaceVariant,
                softWrap = false,
            )
        }
    }
}

/** A slider with a button a step either way, for a value a finger cannot land on. */
@Composable
internal fun SliderElement(slider: Node.Slider) {
    val actions = LocalComponentActions.current
    val field = field(slider.id, slider.value)
    val name = slider.label ?: slider.id
    fun set(value: Double) {
        val next = snap(value, slider)
        if (next != field.value) {
            field.change(next)
            actions.send(changed(slider.id, JsonPrimitive(next)))
        }
    }
    Labelled(slider.label) {
        Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically) {
            IconButton(onClick = { set(field.value - slider.step) }, enabled = field.value > slider.min) {
                Icon(Icons.Rounded.Remove, contentDescription = "Less $name", modifier = Modifier.size(Tokens.Icon.md))
            }
            Slider(
                // Compose counts in floats, too coarse for a narrow range of large numbers.
                value = ((field.value - slider.min) / (slider.max - slider.min)).toFloat(),
                onValueChange = { set(slider.min + it.toDouble() * (slider.max - slider.min)) },
                colors = SliderDefaults.colors(inactiveTrackColor = wash(0.12f)),
                modifier = Modifier.weight(1f).semantics {
                    contentDescription = name
                    stateDescription = number(field.value)
                },
            )
            IconButton(onClick = { set(field.value + slider.step) }, enabled = field.value < slider.max) {
                Icon(Icons.Rounded.Add, contentDescription = "More $name", modifier = Modifier.size(Tokens.Icon.md))
            }
            Text(
                number(field.value),
                style = TextScale.NORMAL.style,
                textAlign = TextAlign.End,
                softWrap = false,
                // The slider says it.
                modifier = Modifier.widthIn(min = Tokens.Space.xxxl).clearAndSetSemantics {},
            )
        }
    }
}

private fun number(value: Double): String = plain(BigDecimal(value.toString()))

/**
 * [value] on the step grid from `min`, to the decimals `min` and `step` are
 * written with, so seven steps of 0.05 read 0.35. As the desktop's `snap`.
 */
internal fun snap(value: Double, slider: Node.Slider): Double {
    fun decimals(of: Double) = BigDecimal(of.toString()).stripTrailingZeros().scale().coerceIn(0, 12)
    val scale = 10.0.pow(maxOf(decimals(slider.min), decimals(slider.step)))
    val stepped = slider.min + round((value - slider.min) / slider.step) * slider.step
    val rounded = round(stepped * scale) / scale
    return (if (rounded.isFinite()) rounded else stepped).coerceIn(slider.min, slider.max)
}
