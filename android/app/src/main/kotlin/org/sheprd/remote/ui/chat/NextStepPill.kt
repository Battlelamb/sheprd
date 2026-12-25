package org.sheprd.remote.ui.chat

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.ExperimentalFoundationApi
import androidx.compose.foundation.background
import androidx.compose.foundation.combinedClickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.Add
import androidx.compose.material.icons.filled.ArrowUpward
import androidx.compose.material.icons.filled.Close
import androidx.compose.material.icons.outlined.ThumbUp
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.mutableStateMapOf
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.semantics.clearAndSetSemantics
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import org.sheprd.model.NextSuggestion
import org.sheprd.model.PaneKey
import org.sheprd.remote.ui.design.Tokens

/**
 * The agent message whose suggestion the person dismissed, per chat, for as long as the
 * app runs, so the pill stays away when they leave the chat and come back.
 */
internal object NextStepDismissals {
    data class Dismissal(val entry: Long, val hints: Set<String>)

    private val dismissed = mutableStateMapOf<PaneKey, Dismissal>()

    fun of(key: PaneKey): Dismissal? = dismissed[key]

    fun dismiss(key: PaneKey, entry: Long, hints: Set<String>) {
        dismissed[key] = Dismissal(entry, hints)
    }
}

/**
 * The agent's suggested next messages above the composer row. One shows as [NextStepPill];
 * several show under a "Suggested next" header with one ✕ dismissing them all, the main
 * one filled and the others outlined, each sending its own text on tap and editing it in
 * the composer on long-press. While [adding], both gestures append to the draft.
 * When [asks], the reply ended with a question and the main suggestion is its answer, Yes,
 * shown with a thumbs-up and without the header text.
 */
@Composable
internal fun NextStepSuggestions(
    suggestions: List<NextSuggestion>,
    onSend: (NextSuggestion) -> Unit,
    onEdit: (List<NextSuggestion>) -> Unit,
    onDismiss: () -> Unit,
    modifier: Modifier = Modifier,
    asks: Boolean = false,
    adding: Boolean = false,
) {
    if (suggestions.isEmpty()) return
    if (!adding && suggestions.size == 1) {
        val step = suggestions.first()
        NextStepPill(
            step.label,
            onSend = { onSend(step) },
            onEdit = { onEdit(listOf(step)) },
            onDismiss = onDismiss,
            modifier = modifier,
            answer = asks,
        )
        return
    }
    Column(modifier = modifier.fillMaxWidth(), verticalArrangement = Arrangement.spacedBy(6.dp)) {
        Row(verticalAlignment = Alignment.CenterVertically) {
            // Led by Yes, the answer to the reply's question, the list needs no header text;
            // its ✕ stays.
            Text(
                when {
                    adding -> "Add to draft"
                    asks -> ""
                    else -> "Next · Hold to combine"
                },
                style = MaterialTheme.typography.labelMedium,
                fontWeight = FontWeight.SemiBold,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
                modifier = Modifier.weight(1f).padding(start = 18.dp),
            )
            if (suggestions.size > 1) {
                TextButton(onClick = { onEdit(suggestions) }) { Text("Add all") }
            }
            IconButton(onClick = onDismiss) {
                Icon(Icons.Default.Close, contentDescription = "Dismiss suggestions", modifier = Modifier.size(18.dp))
            }
        }
        suggestions.forEachIndexed { index, step ->
            NextStepRow(
                step.label,
                main = index == 0 && !adding,
                adding = adding,
                answer = asks && index == 0,
                onSend = { onSend(step) },
                onEdit = { onEdit(listOf(step)) },
            )
        }
    }
}

/** One of several suggestions: the main one filled with a filled ↑, another outlined with a plain ↑. */
@OptIn(ExperimentalFoundationApi::class)
@Composable
private fun NextStepRow(
    text: String,
    main: Boolean,
    answer: Boolean,
    adding: Boolean,
    onSend: () -> Unit,
    onEdit: () -> Unit,
) {
    val label = if (adding) "Add to draft: $text" else "Send suggested next message: $text"
    val shape = RoundedCornerShape(24.dp)
    Surface(
        shape = shape,
        color = if (main) MaterialTheme.colorScheme.secondaryContainer else MaterialTheme.colorScheme.surface,
        contentColor = if (main) MaterialTheme.colorScheme.onSecondaryContainer else MaterialTheme.colorScheme.onSurface,
        border = if (main) null else BorderStroke(1.dp, MaterialTheme.colorScheme.outlineVariant),
        modifier = Modifier
            .fillMaxWidth()
            .clip(shape)
            .combinedClickable(
                onClickLabel = if (adding) "Add to draft" else "Send",
                onLongClickLabel = "Add to draft",
                onLongClick = onEdit,
                onClick = if (adding) onEdit else onSend,
            )
            .semantics { contentDescription = label },
    ) {
        Row(
            modifier = Modifier.padding(start = 18.dp, end = 6.dp, top = 4.dp, bottom = 4.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(4.dp),
        ) {
            if (answer) AnswerMark()
            // Whole, never ellipsized: a tap sends every word, so every word shows.
            Text(
                text,
                style = MaterialTheme.typography.bodyMedium,
                modifier = Modifier.weight(1f).clearAndSetSemantics {},
            )
            // The entire row, including its icon, handles both gestures.
            if (main) {
                SendArrow()
            } else {
                Icon(
                    if (adding) Icons.Default.Add else Icons.Default.ArrowUpward,
                    contentDescription = null,
                    modifier = Modifier.padding(Tokens.Space.l).size(Tokens.Icon.lg),
                )
            }
        }
    }
}

/**
 * The agent's suggested next message as a pill above the composer row: tap it or ↑ to send
 * it, long-press to edit it in the composer, ✕ to dismiss it. The [answer] to the reply's
 * question, Yes, wears a thumbs-up.
 */
@OptIn(ExperimentalFoundationApi::class)
@Composable
internal fun NextStepPill(
    text: String,
    onSend: () -> Unit,
    onEdit: () -> Unit,
    onDismiss: () -> Unit,
    modifier: Modifier = Modifier,
    answer: Boolean = false,
) {
    val label = "Send suggested next message: $text"
    val shape = RoundedCornerShape(28.dp)
    Surface(
        shape = shape,
        color = MaterialTheme.colorScheme.secondaryContainer,
        contentColor = MaterialTheme.colorScheme.onSecondaryContainer,
        modifier = modifier
            .fillMaxWidth()
            .clip(shape)
            .combinedClickable(
                onClickLabel = "Send",
                onLongClickLabel = "Add to draft",
                onLongClick = onEdit,
                onClick = onSend,
            )
            .semantics { contentDescription = label },
    ) {
        Row(
            modifier = Modifier.padding(start = 18.dp, end = 6.dp, top = 6.dp, bottom = 6.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(4.dp),
        ) {
            Column(modifier = Modifier.weight(1f).clearAndSetSemantics {}) {
                // Yes answers the reply's question: it needs no "Next".
                if (!answer) {
                    Text(
                        "Next",
                        style = MaterialTheme.typography.labelSmall,
                        fontWeight = FontWeight.SemiBold,
                        color = MaterialTheme.colorScheme.onSecondaryContainer.copy(alpha = 0.72f),
                    )
                }
                Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                    if (answer) AnswerMark()
                    // Whole, never ellipsized: a tap sends every word, so every word shows.
                    Text(
                        text,
                        style = MaterialTheme.typography.bodyMedium,
                    )
                }
            }
            IconButton(onClick = onDismiss) {
                Icon(Icons.Default.Close, contentDescription = "Dismiss suggestion", modifier = Modifier.size(18.dp))
            }
            SendArrow()
        }
    }
}

/** Leave both tap and hold to the parent, even over the arrow. */
@Composable
private fun SendArrow() {
    Icon(
        Icons.Default.ArrowUpward,
        contentDescription = null,
        tint = MaterialTheme.colorScheme.onPrimary,
        modifier = Modifier.padding(Tokens.Space.xs).size(Tokens.Size.composerButton)
            .background(MaterialTheme.colorScheme.primary, CircleShape).padding(Tokens.Space.m),
    )
}

/** The thumbs-up beside Yes, the answer to the reply's question; the row's label already says it. */
@Composable
private fun AnswerMark() {
    Icon(Icons.Outlined.ThumbUp, contentDescription = null, modifier = Modifier.size(16.dp))
}
