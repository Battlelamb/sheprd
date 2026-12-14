package org.sheprd.remote.ui.chat

import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.IntrinsicSize
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.width
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.onClick
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import org.sheprd.model.Entry
import org.sheprd.model.EntryKind

/** How a chat's title relates to its prompts. */
internal object ChatTitle {
    /**
     * Whether [title] only repeats the start of [prompt], as the desktop names a chat after its
     * latest prompt: the prompt's words on one line, cut with an ellipsis. A screen showing both
     * can then show the prompt alone.
     */
    fun repeats(title: String, prompt: String): Boolean {
        val shown = words(title)
        val head = shown.removeSuffix("…").trimEnd()
        return head.isNotEmpty() && words(prompt).startsWith(head)
    }

    /** The text of the latest prompt in [entries]; null before the first one. */
    fun latestPrompt(entries: List<Entry>): String? =
        (entries.lastOrNull { it.kind is EntryKind.User }?.kind as? EntryKind.User)?.text

    private fun words(text: String): String = text.trim().split(Regex("\\s+")).filter { it.isNotEmpty() }.joinToString(" ")
}

/** The latest prompt, three lines at most, over the top of the chat while it is scrolled away; a tap scrolls back to it. */
@Composable
internal fun PinnedPromptCard(text: String, onReveal: () -> Unit, modifier: Modifier = Modifier) {
    Surface(
        color = MaterialTheme.colorScheme.primaryContainer,
        contentColor = MaterialTheme.colorScheme.onPrimaryContainer,
        shape = MaterialTheme.shapes.large,
        shadowElevation = 8.dp,
        modifier = modifier.fillMaxWidth().padding(horizontal = 12.dp, vertical = 6.dp),
    ) {
        PinnedPromptText(text, onReveal, Modifier.padding(horizontal = 14.dp, vertical = 10.dp))
    }
}

/** The prompt with its accent bar. */
@Composable
private fun PinnedPromptText(text: String, onReveal: () -> Unit, modifier: Modifier = Modifier) {
    Row(
        modifier = Modifier
            .fillMaxWidth()
            .clickable(onClick = onReveal)
            .testTag("chat-pinned-prompt")
            .semantics {
                contentDescription = "Your prompt: $text"
                onClick(label = "Scroll to it") { onReveal(); true }
            }
            .then(modifier)
            .height(IntrinsicSize.Min),
        horizontalArrangement = Arrangement.spacedBy(10.dp),
    ) {
        Box(Modifier.width(4.dp).fillMaxHeight().background(MaterialTheme.colorScheme.primary, MaterialTheme.shapes.extraSmall))
        Text(
            text = text,
            style = MaterialTheme.typography.titleSmall.copy(fontWeight = FontWeight.SemiBold),
            maxLines = 3,
            overflow = TextOverflow.Ellipsis,
            modifier = Modifier.weight(1f),
        )
    }
}
