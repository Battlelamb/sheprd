package org.sheprd.remote.ui.design

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.BasicTextField
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.rounded.Add
import androidx.compose.material.icons.rounded.ArrowUpward
import androidx.compose.material.icons.rounded.Mic
import androidx.compose.material.icons.rounded.Stop
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.graphics.Canvas
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.ImageBitmap
import androidx.compose.ui.graphics.Paint
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.TextRange
import androidx.compose.ui.text.input.TextFieldValue
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.tooling.preview.Preview
import androidx.compose.ui.unit.dp
import org.sheprd.remote.ui.theme.SheprdTheme

/** What the composer's one trailing button does. */
enum class ComposerAction(internal val label: String) {
    DICTATE("Dictate"),
    STOP_DICTATING("Stop dictating"),

    /** Dictation ended; its last words are still being settled. */
    FINISH_DICTATING("Finishing dictation"),
    SEND("Send"),
    STOP("Stop turn"),
}

/**
 * The message field: one flat, outlined pill with [attach] at its start, the draft,
 * and one trailing button for [action]. It grows upward with the draft, up to
 * six lines, while both buttons stay on the last line. [pictures] sit above
 * the draft, inside the pill.
 */
@Composable
fun ComposerBar(
    value: String,
    onValueChange: (String) -> Unit,
    placeholder: String,
    action: ComposerAction,
    onAction: () -> Unit,
    modifier: Modifier = Modifier,
    actionEnabled: Boolean = true,
    focusRequester: FocusRequester = remember { FocusRequester() },
    pictures: (@Composable () -> Unit)? = null,
    selection: TextFieldValue? = null,
    onSelection: (TextFieldValue) -> Unit = {},
    attach: @Composable () -> Unit,
) {
    val colors = MaterialTheme.colorScheme
    val style = MaterialTheme.typography.bodyLarge.copy(color = colors.onSurface)
    Surface(
        modifier = modifier.fillMaxWidth(),
        shape = RoundedCornerShape(Tokens.Radius.xl),
        // The lowest container is white in light themes but near black in dark
        // ones, where the field is the lighter surface.
        color = if (LocalIsDarkTheme.current) colors.surfaceContainerHigh else colors.surfaceContainerLowest,
        border = BorderStroke(1.dp, colors.outlineVariant.copy(alpha = 0.5f)),
    ) {
        Column(Modifier.padding(Tokens.Space.xs)) {
            if (pictures != null) {
                Box(Modifier.padding(start = Tokens.Space.m, end = Tokens.Space.m, top = Tokens.Space.m, bottom = Tokens.Space.xs)) { pictures() }
            }
            Row(verticalAlignment = Alignment.Bottom) {
                attach()
                var local by remember { mutableStateOf(TextFieldValue(value, TextRange(value.length))) }
                val field = (selection ?: local).takeIf { it.text == value } ?: TextFieldValue(value, TextRange(value.length))
                BasicTextField(
                    value = field,
                    onValueChange = { next ->
                        local = next
                        onSelection(next)
                        if (next.text != value) onValueChange(next.text)
                    },
                    textStyle = style,
                    maxLines = 6,
                    cursorBrush = SolidColor(colors.primary),
                    modifier = Modifier.weight(1f).focusRequester(focusRequester),
                    decorationBox = { inner ->
                        Box(
                            Modifier
                                .heightIn(min = Tokens.Size.tapTargetAndroid)
                                .padding(horizontal = Tokens.Space.m, vertical = Tokens.Space.l),
                            contentAlignment = Alignment.CenterStart,
                        ) {
                            if (value.isEmpty()) {
                                Text(
                                    placeholder,
                                    style = style,
                                    color = colors.onSurfaceVariant,
                                    maxLines = 1,
                                    overflow = TextOverflow.Ellipsis,
                                )
                            }
                            inner()
                        }
                    },
                )
                TrailingButton(action, actionEnabled, onAction)
            }
        }
    }
}

@Composable
private fun TrailingButton(action: ComposerAction, enabled: Boolean, onClick: () -> Unit) {
    val colors = MaterialTheme.colorScheme
    val stopFill = Tokens.StatusSolid.blocked
    when (action) {
        ComposerAction.DICTATE -> ComposerButton(Icons.Rounded.Mic, action.label, onClick, enabled = enabled)
        ComposerAction.STOP_DICTATING, ComposerAction.STOP ->
            ComposerButton(Icons.Rounded.Stop, action.label, onClick, fill = stopFill, ink = Color.White)
        ComposerAction.FINISH_DICTATING ->
            ComposerButton(Icons.Rounded.Stop, action.label, onClick, fill = stopFill, ink = Color.White, enabled = false, busy = true)
        ComposerAction.SEND -> ComposerButton(
            Icons.Rounded.ArrowUpward,
            action.label,
            onClick,
            // Disabled is an empty ring with a faint arrow, never a second filled
            // colour, so it can't be mistaken for ready at a glance.
            fill = if (enabled) colors.primary else Color.Transparent,
            ink = if (enabled) colors.onPrimary else colors.onSurface.copy(alpha = 0.38f),
            border = if (enabled) null else BorderStroke(1.5.dp, colors.outline.copy(alpha = 0.5f)),
            enabled = enabled,
        )
    }
}

/**
 * A round button inside a [ComposerBar]: `Tokens.Size.composerButton` across
 * in a soft fill, with a touch target of `Tokens.Size.tapTargetAndroid`.
 */
@Composable
fun ComposerButton(
    icon: ImageVector,
    contentDescription: String,
    onClick: () -> Unit,
    modifier: Modifier = Modifier,
    fill: Color = MaterialTheme.colorScheme.onSurface.copy(alpha = 0.08f),
    ink: Color = MaterialTheme.colorScheme.onSurface,
    border: BorderStroke? = null,
    enabled: Boolean = true,
    busy: Boolean = false,
) {
    Box(modifier.size(Tokens.Size.tapTargetAndroid), contentAlignment = Alignment.Center) {
        Surface(
            onClick = onClick,
            enabled = enabled,
            shape = CircleShape,
            color = fill,
            contentColor = ink,
            border = border,
            modifier = Modifier
                .size(Tokens.Size.composerButton)
                .semantics { this.contentDescription = contentDescription },
        ) {
            Box(contentAlignment = Alignment.Center) {
                if (busy) {
                    CircularProgressIndicator(Modifier.size(Tokens.Icon.md), color = ink, strokeWidth = 2.dp)
                } else {
                    Icon(icon, contentDescription = null, modifier = Modifier.size(Tokens.Icon.md))
                }
            }
        }
    }
}

/** A picture for the catalog: two flat halves, so cropping and rounding show. */
private fun samplePicture(): ImageBitmap = ImageBitmap(64, 64).also { bitmap ->
    val canvas = Canvas(bitmap)
    canvas.drawRect(0f, 0f, 64f, 40f, Paint().apply { color = Color(0xFF8FB8D8) })
    canvas.drawRect(0f, 40f, 64f, 64f, Paint().apply { color = Color(0xFF4F7C6A) })
}

/** The states of a [ComposerBar], for the catalog and the preview. */
@Composable
internal fun ComposerBarSamples() {
    val attach = @Composable { ComposerButton(Icons.Rounded.Add, "Attach", onClick = {}) }
    val sample = remember { samplePicture() }
    var empty by remember { mutableStateOf("") }
    ComposerBar(
        empty,
        { empty = it },
        "Message Claude",
        action = if (empty.isBlank()) ComposerAction.DICTATE else ComposerAction.SEND,
        onAction = { empty = "" },
        attach = attach,
    )
    var draft by remember { mutableStateOf("Fix the failing test, then commit and open a pull request with screenshots") }
    ComposerBar(draft, { draft = it }, "Message Claude", action = ComposerAction.SEND, onAction = {}, actionEnabled = draft.isNotBlank(), attach = attach)
    ComposerBar("Fix the", {}, "Message Claude", action = ComposerAction.STOP_DICTATING, onAction = {}, attach = attach)
    ComposerBar("Fix the test", {}, "Message Claude", action = ComposerAction.FINISH_DICTATING, onAction = {}, attach = attach)
    ComposerBar("", {}, "Message Claude", action = ComposerAction.STOP, onAction = {}, attach = attach)
    var pictures by remember { mutableIntStateOf(2) }
    ComposerBar(
        "Match these",
        {},
        "Message Claude",
        // Nothing is sent until the picture being read has joined the message.
        action = ComposerAction.SEND,
        onAction = {},
        actionEnabled = false,
        pictures = {
            ComposerPictures {
                repeat(pictures) { ComposerPicture(sample, "Photo ${it + 1}", onRemove = { pictures -= 1 }) }
                ComposerPicturePending()
            }
        },
        attach = attach,
    )
}

@Preview(name = "Composer")
@Composable
private fun ComposerBarPreview() {
    SheprdTheme {
        Column(Modifier.padding(Tokens.Space.xl), verticalArrangement = Arrangement.spacedBy(Tokens.Space.l)) { ComposerBarSamples() }
    }
}
