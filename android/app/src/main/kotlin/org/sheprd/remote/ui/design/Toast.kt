package org.sheprd.remote.ui.design

import androidx.compose.animation.core.animateFloatAsState
import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.sizeIn
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.rounded.AccountTree
import androidx.compose.material.icons.rounded.Check
import androidx.compose.material.icons.rounded.CheckCircle
import androidx.compose.material.icons.rounded.WifiOff
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.Icon
import androidx.compose.material3.LinearProgressIndicator
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.tooling.preview.Preview
import androidx.compose.ui.unit.dp
import org.sheprd.remote.ui.theme.SheprdTheme

/** What leads a [Toast]: a state glyph in its tone, or a spinner while work runs. */
sealed interface ToastLead {
    data class Glyph(val icon: ImageVector, val tone: Color) : ToastLead
    data object Progress : ToastLead
}

/**
 * A capsule above the navigation that reports a state or a step: its lead
 * inside a soft tinted well, a title, an optional detail (such as "Cloning · 3 s"),
 * and at most one action. Set [compact] for brief confirmations (such as
 * "Pulled main" or "Copied") so the capsule hugs its content instead of
 * spanning the width.
 */
@Composable
fun Toast(
    title: String,
    lead: ToastLead,
    modifier: Modifier = Modifier,
    detail: String? = null,
    /** Lines the detail may wrap to, such as a whole failure reason. */
    detailMaxLines: Int = 1,
    /** How far the work is, 0 to 1: a thin bar under the detail. */
    progress: Float? = null,
    /** Hugs its content width for brief confirmations instead of filling the row. */
    compact: Boolean = false,
    actionLabel: String? = null,
    onAction: (() -> Unit)? = null,
    onClick: (() -> Unit)? = null,
) {
    val content: @Composable () -> Unit = {
        Row(
            modifier = Modifier
                .sizeIn(minHeight = Tokens.Size.tapTargetAndroid)
                .padding(
                    start = Tokens.Space.m,
                    end = if (actionLabel != null) Tokens.Space.xs else Tokens.Space.xl,
                    top = Tokens.Space.s,
                    bottom = Tokens.Space.s,
                ),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(if (compact) Tokens.Space.m else Tokens.Space.l),
        ) {
            when (lead) {
                is ToastLead.Glyph -> Box(
                    modifier = Modifier
                        .size(Tokens.Size.agentIconMedium)
                        .clip(CircleShape)
                        .background(lead.tone.copy(alpha = Tokens.Opacity.tint)),
                    contentAlignment = Alignment.Center,
                ) {
                    Icon(lead.icon, contentDescription = null, tint = lead.tone, modifier = Modifier.size(Tokens.Icon.sm))
                }
                ToastLead.Progress -> Box(
                    modifier = Modifier
                        .size(Tokens.Size.agentIconMedium)
                        .clip(CircleShape)
                        .background(MaterialTheme.colorScheme.primary.copy(alpha = Tokens.Opacity.tint)),
                    contentAlignment = Alignment.Center,
                ) {
                    if (rememberReduceMotion()) {
                        CircularProgressIndicator(
                            progress = { (progress ?: 0.72f).coerceIn(0.18f, 1f) },
                            modifier = Modifier.size(Tokens.Icon.sm),
                            strokeWidth = 2.dp,
                            trackColor = Color.Transparent,
                        )
                    } else {
                        CircularProgressIndicator(Modifier.size(Tokens.Icon.sm), strokeWidth = 2.dp)
                    }
                }
            }
            val textModifier = if (compact) Modifier.widthIn(max = 260.dp) else Modifier.weight(1f)
            Column(textModifier, verticalArrangement = Arrangement.spacedBy(1.dp)) {
                Text(title, style = MaterialTheme.typography.bodyMedium, fontWeight = FontWeight.Medium, maxLines = 1, overflow = TextOverflow.Ellipsis)
                if (detail != null) {
                    Text(
                        detail,
                        style = MaterialTheme.typography.labelSmall.copy(fontFeatureSettings = "tnum"),
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                        maxLines = detailMaxLines,
                        overflow = TextOverflow.Ellipsis,
                    )
                }
                if (progress != null) {
                    val shown by animateFloatAsState(progress.coerceIn(0f, 1f), label = "toast_progress")
                    LinearProgressIndicator(
                        progress = { shown },
                        modifier = Modifier.fillMaxWidth().padding(top = Tokens.Space.xs).height(3.dp),
                        drawStopIndicator = {},
                    )
                }
            }
            if (actionLabel != null && onAction != null) {
                SheprdButton(actionLabel, onClick = onAction, role = ButtonRole.QUIET)
            }
        }
    }
    // A capsule at one line; a wrapped detail keeps the same corners.
    val shape = RoundedCornerShape(Tokens.Size.tapTargetAndroid / 2 + Tokens.Space.s)
    val border = BorderStroke(1.dp, MaterialTheme.colorScheme.outlineVariant.copy(alpha = 0.55f))
    val surfaceModifier = modifier
        .then(if (compact) Modifier else Modifier.fillMaxWidth())
        .semantics { liveRegion = LiveRegionMode.Polite }
    if (onClick != null) {
        Surface(onClick = onClick, modifier = surfaceModifier, shape = shape, color = MaterialTheme.colorScheme.surfaceContainerHigh, border = border, shadowElevation = 3.dp) { content() }
    } else {
        Surface(modifier = surfaceModifier, shape = shape, color = MaterialTheme.colorScheme.surfaceContainerHigh, border = border, shadowElevation = 3.dp) { content() }
    }
}

@Preview(name = "Toasts")
@Composable
private fun ToastPreview() {
    SheprdTheme {
        Column(Modifier.padding(Tokens.Space.xl), verticalArrangement = Arrangement.spacedBy(Tokens.Space.m)) {
            Toast("Pulled main", ToastLead.Glyph(Icons.Rounded.AccountTree, Tokens.Status.idle.current), detail = "herdr-gpui", compact = true)
            Toast("Copied to clipboard", ToastLead.Glyph(Icons.Rounded.Check, Tokens.Status.done.current), compact = true)
            Toast("studio is offline", ToastLead.Glyph(Icons.Rounded.WifiOff, Tokens.Tone.held.current), detail = "Last seen 4 min ago")
            Toast("Creating relay-fix", ToastLead.Progress, detail = "Git is checking out files · 3 s", progress = 0.4f)
            Toast("relay-fix is ready", ToastLead.Glyph(Icons.Rounded.CheckCircle, Tokens.Status.idle.current), actionLabel = "Open", onAction = {})
        }
    }
}
