package org.sheprd.remote.ui.design

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.Image
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.aspectRatio
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.pager.HorizontalPager
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.foundation.pager.rememberPagerState
import androidx.compose.foundation.selection.selectable
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.rounded.Share
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.LinearProgressIndicator
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.ModalBottomSheet
import androidx.compose.material3.Text
import androidx.compose.material3.rememberModalBottomSheetState
import androidx.compose.runtime.Composable
import androidx.compose.runtime.Immutable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.snapshotFlow
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.ImageBitmap
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.dp
import kotlinx.coroutines.launch

/** One look a share card comes in: its name, a short line, and its shape (width over height). */
@Immutable
data class CardDesignOption(val id: String, val name: String, val blurb: String, val aspectRatio: Float)

/** What a design's preview shows: a placeholder while it loads, the card, or why there is none. */
sealed interface CardPreview {
    data object Loading : CardPreview

    class Ready(val image: ImageBitmap) : CardPreview

    data class Unavailable(val message: String) : CardPreview
}

/** The tallest a preview draws; landscape cards fit the page's width instead. */
private val PreviewHeight = 300.dp

/**
 * Picks the look of a card to share: every design as a swipeable preview
 * with its name and a short line, and one prominent Share button for the
 * design in front. Swiping or tapping a preview selects it. Previews load
 * lazily: [onPreviewNeeded] runs once a design's page is first drawn, and
 * [preview] shows a placeholder at the card's shape until it is ready.
 */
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
    val start = options.indexOfFirst { it.id == selectedId }.coerceAtLeast(0)
    val pager = rememberPagerState(initialPage = start) { options.size }
    val scope = rememberCoroutineScope()
    LaunchedEffect(pager, options) {
        snapshotFlow { pager.settledPage }.collect { page -> options.getOrNull(page)?.let { onSelect(it.id) } }
    }
    Column(modifier.fillMaxWidth(), verticalArrangement = Arrangement.spacedBy(Tokens.Space.l)) {
        HorizontalPager(
            state = pager,
            key = { options[it].id },
            contentPadding = PaddingValues(horizontal = Tokens.Space.xxxl * 2),
            pageSpacing = Tokens.Space.l,
            modifier = Modifier.fillMaxWidth(),
        ) { page ->
            val option = options[page]
            LaunchedEffect(option.id) { onPreviewNeeded(option) }
            val selected = page == pager.currentPage
            CardDesignPage(
                option = option,
                preview = preview(option),
                selected = selected,
                onClick = { scope.launch { pager.animateScrollToPage(page) } },
            )
        }
        Column(Modifier.padding(horizontal = Tokens.Space.xl), verticalArrangement = Arrangement.spacedBy(Tokens.Space.m)) {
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
private fun CardDesignPage(option: CardDesignOption, preview: CardPreview, selected: Boolean, onClick: () -> Unit) {
    val shape = RoundedCornerShape(Tokens.Radius.sm)
    Column(
        modifier = Modifier
            .fillMaxWidth()
            .selectable(selected = selected, onClick = onClick, role = Role.RadioButton)
            .semantics(mergeDescendants = true) { contentDescription = "${option.name} card: ${option.blurb}" },
        horizontalAlignment = Alignment.CenterHorizontally,
        verticalArrangement = Arrangement.spacedBy(Tokens.Space.s),
    ) {
        Box(Modifier.fillMaxWidth().height(PreviewHeight), contentAlignment = Alignment.Center) {
            val outline = if (selected) {
                BorderStroke(2.dp, MaterialTheme.colorScheme.primary)
            } else {
                BorderStroke(1.dp, MaterialTheme.colorScheme.outlineVariant)
            }
            Box(
                Modifier
                    .aspectRatio(option.aspectRatio, matchHeightConstraintsFirst = option.aspectRatio < 1f)
                    .clip(shape)
                    .background(MaterialTheme.colorScheme.surfaceContainerHighest)
                    .border(outline, shape),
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
                    is CardPreview.Unavailable -> Text(
                        preview.message,
                        style = MaterialTheme.typography.labelMedium,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                        textAlign = TextAlign.Center,
                        modifier = Modifier.padding(Tokens.Space.l),
                    )
                }
            }
        }
        Text(
            option.name,
            style = MaterialTheme.typography.titleSmall,
            fontWeight = FontWeight.SemiBold,
            color = if (selected) MaterialTheme.colorScheme.onSurface else MaterialTheme.colorScheme.onSurfaceVariant,
        )
        Text(option.blurb, style = MaterialTheme.typography.labelMedium, color = MaterialTheme.colorScheme.onSurfaceVariant, maxLines = 2)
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
