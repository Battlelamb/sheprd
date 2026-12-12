package org.sheprd.remote.ui.design

import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.rounded.CallMerge
import androidx.compose.material.icons.rounded.Check
import androidx.compose.material.icons.rounded.Close
import androidx.compose.material.icons.rounded.Edit
import androidx.compose.material.icons.rounded.HourglassEmpty
import androidx.compose.material.icons.rounded.Schedule
import androidx.compose.material.icons.rounded.Warning
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.tooling.preview.Preview
import androidx.compose.ui.unit.dp
import org.sheprd.model.Home
import org.sheprd.remote.ui.theme.SheprdTheme

/** How a [Pill] fills: the tone at 15% with tone text, the solid tone with white text, or a neutral fill. */
enum class PillStyle { TINTED, FILLED, NEUTRAL }

/**
 * A capsule label: tags, pull request numbers, counts and states. Text is
 * labelSmall semibold with tabular digits; an optional leading glyph uses
 * `Tokens.Icon.xs` so it never shrinks below legibility.
 */
@Composable
fun Pill(
    text: String,
    modifier: Modifier = Modifier,
    tone: Color = MaterialTheme.colorScheme.primary,
    style: PillStyle = PillStyle.TINTED,
    icon: ImageVector? = null,
    // The tone's text shade (`Tokens.*Ink`) when tinted, and the fill under
    // white words (`Tokens.*Solid`) when filled; the tone itself when null.
    toneInk: Color? = null,
    toneSolid: Color? = null,
) {
    val (fill, ink) = when (style) {
        PillStyle.TINTED -> tone.copy(alpha = Tokens.Opacity.tint) to (toneInk ?: tone)
        PillStyle.FILLED -> (toneSolid ?: tone) to Color.White
        PillStyle.NEUTRAL -> MaterialTheme.colorScheme.surfaceContainerHighest to MaterialTheme.colorScheme.onSurfaceVariant
    }
    Surface(modifier = modifier, color = fill, shape = RoundedCornerShape(50)) {
        Row(
            modifier = Modifier.padding(horizontal = Tokens.Space.m, vertical = Tokens.Space.xxs),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(Tokens.Space.xs),
        ) {
            if (icon != null) Icon(icon, contentDescription = null, tint = ink, modifier = Modifier.size(Tokens.Icon.xs))
            Text(
                text = text,
                color = ink,
                style = MaterialTheme.typography.labelSmall.copy(fontWeight = FontWeight.SemiBold, fontFeatureSettings = "tnum"),
                maxLines = 1,
            )
        }
    }
}

/** The glyph each pull request tone shows beside its color, as on iOS. */
fun Home.PullRequest.Tone.icon(): ImageVector = when (this) {
    Home.PullRequest.Tone.ATTENTION -> Icons.Rounded.Close
    Home.PullRequest.Tone.HELD -> Icons.Rounded.Warning
    Home.PullRequest.Tone.WAITING -> Icons.Rounded.Schedule
    Home.PullRequest.Tone.QUEUED -> Icons.Rounded.HourglassEmpty
    Home.PullRequest.Tone.READY -> Icons.Rounded.Check
    Home.PullRequest.Tone.MERGED -> Icons.AutoMirrored.Rounded.CallMerge
    Home.PullRequest.Tone.OTHER -> Icons.Rounded.Edit
}

/** A pull request's number in its tone, with the tone's glyph. */
@Composable
fun PullRequestPill(pr: Home.PullRequest, modifier: Modifier = Modifier) {
    Pill(text = "#${pr.number}", modifier = modifier, tone = pr.tone.token().current, icon = pr.tone.icon(), toneInk = pr.tone.ink().current)
}

/** Commits pushed without a pull request yet. */
@Composable
fun UnopenedPrPill(commits: Int, modifier: Modifier = Modifier) {
    Pill(text = "+PR ($commits)", modifier = modifier, style = PillStyle.NEUTRAL)
}

/** A tag in its hashed repository tint. */
@Composable
fun TagPill(tag: String, modifier: Modifier = Modifier, selected: Boolean = false) {
    val name = tag.lowercase()
    Pill(
        text = tag,
        modifier = modifier,
        tone = Tokens.repoTint(name).current,
        style = if (selected) PillStyle.FILLED else PillStyle.TINTED,
        toneInk = Tokens.repoInk(name).current,
        toneSolid = Tokens.repoSolid(name),
    )
}

/** A workspace with uncommitted changes: a gold pencil tile. */
@Composable
fun UncommittedMark(modifier: Modifier = Modifier) {
    val color = Tokens.Tone.waiting.current
    val shape = RoundedCornerShape(6.dp)
    Box(
        modifier = modifier
            .size(Tokens.Size.agentIconSmall)
            .clip(shape)
            .background(color.copy(alpha = Tokens.Opacity.tint))
            .border(1.dp, color.copy(alpha = 0.55f), shape),
        contentAlignment = Alignment.Center,
    ) {
        Icon(Icons.Rounded.Edit, contentDescription = "Uncommitted changes", tint = color, modifier = Modifier.size(Tokens.Icon.xs))
    }
}

@Preview(name = "Pills")
@Composable
private fun PillsPreview() {
    SheprdTheme {
        Row(Modifier.padding(Tokens.Space.xl), horizontalArrangement = Arrangement.spacedBy(Tokens.Space.s), verticalAlignment = Alignment.CenterVertically) {
            TagPill("ios")
            TagPill("relay", selected = true)
            Pill("2 need you", tone = Tokens.Status.blocked.current)
            UnopenedPrPill(3)
            Home.PullRequest.Tone.entries.take(3).forEach { tone -> Pill("#42", tone = tone.token().current, icon = tone.icon()) }
            UncommittedMark()
        }
    }
}
