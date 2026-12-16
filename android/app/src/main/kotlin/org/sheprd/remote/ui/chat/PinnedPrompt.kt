package org.sheprd.remote.ui.chat

import androidx.compose.animation.AnimatedVisibility
import androidx.compose.animation.core.tween
import androidx.compose.animation.expandVertically
import androidx.compose.animation.fadeIn
import androidx.compose.animation.fadeOut
import androidx.compose.animation.shrinkVertically
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.ArrowUpward
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.onClick
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import org.sheprd.model.Entry
import org.sheprd.model.EntryKind
import org.sheprd.remote.ui.design.Tokens
import org.sheprd.remote.ui.design.rememberReduceMotion

/** The prompt for the response currently scrolled into view. */
internal data class StickyPrompt(val index: Int, val text: String)

/** How a chat's title relates to its prompts. */
internal object ChatTitle {
    /**
     * Whether [title] only repeats the start of [prompt], as the desktop names a chat after its
     * latest prompt: the prompt's words on one line, cut with an ellipsis. A screen showing both
     * can then show the prompt alone.
     */
    fun repeats(title: String, prompt: String): Boolean {
        val shown = oneLine(title)
        val head = shown.removeSuffix("…").trimEnd()
        return head.isNotEmpty() && oneLine(prompt).startsWith(head)
    }

    /** The text of the latest prompt in [entries]; null before the first one. */
    fun latestPrompt(entries: List<Entry>): String? =
        (entries.lastOrNull { it.kind is EntryKind.User }?.kind as? EntryKind.User)?.text

    /**
     * The prompt that owns the row at [firstVisibleIndex] once that prompt itself has scrolled
     * above the viewport. Returns null when no prompt precedes the viewport or when a prompt is
     * already the first visible item.
     */
    fun stickyPrompt(items: List<ChatListItem>, firstVisibleIndex: Int): StickyPrompt? {
        if (items.isEmpty() || firstVisibleIndex <= 0) return null
        val start = firstVisibleIndex.coerceAtMost(items.lastIndex)
        for (i in start downTo 0) {
            val item = items[i]
            if (item is ChatListItem.Prompt) {
                return if (i == firstVisibleIndex) null else StickyPrompt(i, item.text)
            }
        }
        return null
    }

    /** Collapses line breaks and repeated spaces so a prompt reads cleanly on one line. */
    fun oneLine(text: String): String = text.trim().split(Regex("\\s+")).filter { it.isNotEmpty() }.joinToString(" ")
}

/**
 * Animated wrapper for [PinnedPromptCard] that keeps the departing prompt visible during its
 * exit transition and follows Reduce Motion.
 */
@Composable
internal fun PinnedPromptBanner(
    prompt: StickyPrompt?,
    visible: Boolean,
    onReveal: (StickyPrompt) -> Unit,
    modifier: Modifier = Modifier,
    resetKey: Any? = null,
) {
    val still = rememberReduceMotion()
    var shown by remember(resetKey) { mutableStateOf<StickyPrompt?>(null) }
    if (prompt != null) shown = prompt
    val arriving = tween<Float>(Tokens.Motion.quickMillis, easing = Tokens.Easing.enter)
    val leaving = tween<Float>(Tokens.Motion.leaveMillis, easing = Tokens.Easing.exit)
    AnimatedVisibility(
        visible = visible && prompt != null,
        enter = if (still) fadeIn(arriving) else fadeIn(arriving) + expandVertically(tween(Tokens.Motion.quickMillis, easing = Tokens.Easing.enter)),
        exit = if (still) fadeOut(leaving) else fadeOut(leaving) + shrinkVertically(tween(Tokens.Motion.leaveMillis, easing = Tokens.Easing.exit)),
        modifier = modifier,
    ) {
        shown?.let { active -> PinnedPromptCard(active.text, onReveal = { onReveal(active) }) }
    }
}

/**
 * Compact one-line sticky prompt bar pinned at the top of the chat once the active response's
 * prompt scrolls out of view; a tap jumps straight back to that prompt.
 */
@Composable
internal fun PinnedPromptCard(text: String, onReveal: () -> Unit, modifier: Modifier = Modifier) {
    val line = ChatTitle.oneLine(text)
    Surface(
        color = MaterialTheme.colorScheme.primaryContainer,
        contentColor = MaterialTheme.colorScheme.onPrimaryContainer,
        shape = RoundedCornerShape(Tokens.Radius.md),
        shadowElevation = 4.dp,
        modifier = modifier.fillMaxWidth().padding(horizontal = Tokens.Space.l, vertical = Tokens.Space.xs),
    ) {
        Row(
            modifier = Modifier
                .fillMaxWidth()
                .heightIn(min = Tokens.Size.tapTargetAndroid)
                .clickable(role = Role.Button, onClick = onReveal)
                .testTag("chat-pinned-prompt")
                .semantics {
                    contentDescription = "Your prompt: $line"
                    onClick(label = "Jump to start of response") { onReveal(); true }
                }
                .padding(horizontal = Tokens.Space.l, vertical = Tokens.Space.s),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(Tokens.Space.m),
        ) {
            Box(
                Modifier
                    .width(3.dp)
                    .height(18.dp)
                    .background(MaterialTheme.colorScheme.primary, RoundedCornerShape(Tokens.Radius.xs)),
            )
            Text(
                text = line,
                style = MaterialTheme.typography.titleSmall.copy(fontWeight = FontWeight.SemiBold),
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
                modifier = Modifier.weight(1f),
            )
            Icon(
                imageVector = Icons.Default.ArrowUpward,
                contentDescription = null,
                tint = MaterialTheme.colorScheme.onPrimaryContainer.copy(alpha = 0.72f),
                modifier = Modifier.size(Tokens.Icon.sm),
            )
        }
    }
}
