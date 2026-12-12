package org.sheprd.remote.ui.design

import androidx.compose.foundation.Image
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.IntrinsicSize
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.aspectRatio
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.selection.selectable
import androidx.compose.foundation.selection.selectableGroup
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.rounded.CheckCircle
import androidx.compose.material.icons.rounded.Share
import androidx.compose.material.icons.rounded.Warning
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.Icon
import androidx.compose.material3.LinearProgressIndicator
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.ModalBottomSheet
import androidx.compose.material3.Text
import androidx.compose.material3.rememberModalBottomSheetState
import androidx.compose.runtime.Composable
import androidx.compose.runtime.Immutable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.ImageBitmap
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.dp

/** One look a share card comes in: its name, a short line, and its shape (width over height). */
@Immutable
data class CardDesignOption(val id: String, val name: String, val blurb: String, val aspectRatio: Float)

/** What a design's preview shows: a placeholder while it loads, the card, or why there is none. */
sealed interface CardPreview {
    data object Loading : CardPreview

    class Ready(val image: ImageBitmap) : CardPreview

    data class Unavailable(val message: String) : CardPreview
}

/** Show all designs together. Picking a thumbnail changes only the selection until Share is tapped. */
@Composable
fun CardDesignPicker(
    options: List<CardDesignOption>,
    selectedId: String,
    onSelect: (String) -> Unit,
    preview: (CardDesignOption) -> CardPreview,
    onPreviewNeeded: (CardDesignOption) -> Unit,
    onShare: () -> Unit,
    modifier: Modifier = Modifier,
    shareLabel: String = "Share",
    shareEnabled: Boolean = true,
    /** Shows progress in place of the button's action while the share is prepared. */
    sharing: Boolean = false,
    /** A line under the button: why sharing is unavailable, or what went wrong. */
    note: String? = null,
    noteIsWarning: Boolean = false,
) {
    if (options.isEmpty()) return
    // Request the last selection first. The renderer queues the remaining thumbnails.
    LaunchedEffect(options) {
        options.firstOrNull { it.id == selectedId }?.let(onPreviewNeeded)
        options.filterNot { it.id == selectedId }.forEach(onPreviewNeeded)
    }
    Column(
        modifier.fillMaxWidth().padding(horizontal = Tokens.Space.xl),
        verticalArrangement = Arrangement.spacedBy(Tokens.Space.l),
    ) {
        Column(Modifier.selectableGroup(), verticalArrangement = Arrangement.spacedBy(Tokens.Space.l)) {
            options.chunked(2).forEach { row ->
                Row(
                    Modifier.fillMaxWidth().height(IntrinsicSize.Min),
                    horizontalArrangement = Arrangement.spacedBy(Tokens.Space.l),
                ) {
                    row.forEach { option ->
                        CardDesignTile(
                            option = option,
                            preview = preview(option),
                            selected = option.id == selectedId,
                            enabled = !sharing,
                            onClick = { onSelect(option.id) },
                            modifier = Modifier.weight(1f).fillMaxHeight(),
                        )
                    }
                    if (row.size == 1) Spacer(Modifier.weight(1f))
                }
            }
        }
        Column(verticalArrangement = Arrangement.spacedBy(Tokens.Space.m)) {
            if (sharing) LinearProgressIndicator(Modifier.fillMaxWidth())
            SheprdButton(
                text = if (sharing) "Preparing…" else shareLabel,
                onClick = onShare,
                icon = Icons.Rounded.Share,
                enabled = shareEnabled && !sharing,
                modifier = Modifier.fillMaxWidth(),
            )
            if (note != null) {
                Text(
                    note,
                    style = MaterialTheme.typography.labelMedium,
                    color = if (noteIsWarning) Tokens.Tone.held.current else MaterialTheme.colorScheme.onSurfaceVariant,
                    textAlign = TextAlign.Center,
                    modifier = Modifier.fillMaxWidth(),
                )
            }
        }
    }
}

@Composable
private fun CardDesignTile(
    option: CardDesignOption,
    preview: CardPreview,
    selected: Boolean,
    enabled: Boolean,
    onClick: () -> Unit,
    modifier: Modifier,
) {
    val colors = MaterialTheme.colorScheme
    val shape = RoundedCornerShape(Tokens.Radius.md)
    Column(
        modifier = modifier
            .clip(shape)
            .background(if (selected) colors.primary.copy(alpha = Tokens.Opacity.selected) else colors.surfaceContainerLow)
            .border(if (selected) 2.dp else 1.dp, if (selected) colors.primary else colors.outlineVariant, shape)
            .selectable(selected = selected, enabled = enabled, onClick = onClick, role = Role.RadioButton)
            .padding(Tokens.Space.m),
        verticalArrangement = Arrangement.spacedBy(Tokens.Space.xs),
    ) {
        // The same preview area aligns the labels across portrait and landscape designs.
        Box(Modifier.fillMaxWidth().aspectRatio(1.4f), contentAlignment = Alignment.Center) {
            Box(
                Modifier
                    .aspectRatio(option.aspectRatio)
                    .clip(RoundedCornerShape(Tokens.Radius.xs))
                    .background(colors.surfaceContainerHighest),
                contentAlignment = Alignment.Center,
            ) {
                when (preview) {
                    CardPreview.Loading -> CircularProgressIndicator(Modifier.size(Tokens.Icon.lg), strokeWidth = 2.dp)
                    is CardPreview.Ready -> Image(
                        bitmap = preview.image,
                        contentDescription = null,
                        contentScale = ContentScale.Fit,
                        modifier = Modifier.fillMaxSize(),
                    )
                    is CardPreview.Unavailable -> Icon(Icons.Rounded.Warning, null, tint = colors.onSurfaceVariant)
                }
            }
        }
        Row(
            Modifier.fillMaxWidth().padding(horizontal = Tokens.Space.xs),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(Tokens.Space.xs),
        ) {
            Text(
                option.name,
                modifier = Modifier.weight(1f),
                style = MaterialTheme.typography.titleSmall,
                fontWeight = FontWeight.SemiBold,
                color = colors.onSurface,
            )
            if (selected) Icon(Icons.Rounded.CheckCircle, null, Modifier.size(Tokens.Icon.sm), tint = colors.primary)
        }
        Text(
            (preview as? CardPreview.Unavailable)?.message ?: option.blurb,
            style = MaterialTheme.typography.labelMedium,
            color = colors.onSurfaceVariant,
            modifier = Modifier.padding(horizontal = Tokens.Space.xs),
        )
    }
}

/** [CardDesignPicker] in a modal bottom sheet under a title and an optional subtitle. */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun CardDesignPickerSheet(
    title: String,
    onDismiss: () -> Unit,
    options: List<CardDesignOption>,
    selectedId: String,
    onSelect: (String) -> Unit,
    preview: (CardDesignOption) -> CardPreview,
    onPreviewNeeded: (CardDesignOption) -> Unit,
    onShare: () -> Unit,
    subtitle: String? = null,
    shareLabel: String = "Share",
    shareEnabled: Boolean = true,
    sharing: Boolean = false,
    note: String? = null,
    noteIsWarning: Boolean = false,
) {
    ModalBottomSheet(onDismissRequest = onDismiss, sheetState = rememberModalBottomSheetState(skipPartiallyExpanded = true)) {
        // Scrolls so the Share button stays reachable in short windows, such as a phone in landscape.
        Column(
            Modifier.fillMaxWidth().verticalScroll(rememberScrollState()).padding(bottom = Tokens.Space.xxxl),
            verticalArrangement = Arrangement.spacedBy(Tokens.Space.l),
        ) {
            CardDesignPickerHeader(title, subtitle)
            CardDesignPicker(
                options = options,
                selectedId = selectedId,
                onSelect = onSelect,
                preview = preview,
                onPreviewNeeded = onPreviewNeeded,
                onShare = onShare,
                shareLabel = shareLabel,
                shareEnabled = shareEnabled,
                sharing = sharing,
                note = note,
                noteIsWarning = noteIsWarning,
            )
        }
    }
}

/** The sheet's title and subtitle; the catalog draws it in its sheet mock too. */
@Composable
fun CardDesignPickerHeader(title: String, subtitle: String?) {
    Column(Modifier.padding(horizontal = Tokens.Space.xl), verticalArrangement = Arrangement.spacedBy(Tokens.Space.xxs)) {
        Text(title, style = MaterialTheme.typography.titleLarge, fontWeight = FontWeight.SemiBold)
        if (subtitle != null) {
            Text(subtitle, style = MaterialTheme.typography.bodyMedium, color = MaterialTheme.colorScheme.onSurfaceVariant)
        }
    }
}
