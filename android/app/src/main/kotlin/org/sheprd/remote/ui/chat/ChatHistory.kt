package org.sheprd.remote.ui.chat

import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.rounded.ArrowUpward
import androidx.compose.material3.LinearProgressIndicator
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.SideEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import org.sheprd.model.ChatHistory
import org.sheprd.model.ChatHistoryPage
import org.sheprd.model.Entry
import org.sheprd.model.PaneKey
import org.sheprd.model.Transcript
import org.sheprd.remote.data.FleetController
import org.sheprd.remote.net.RemoteStatusException
import org.sheprd.remote.ui.design.ButtonRole
import org.sheprd.remote.ui.design.SheprdButton

internal class EarlierMessages(initial: ChatHistory = ChatHistory(), resume: Boolean = false) {
    var history by mutableStateOf(initial)
    var loading by mutableStateOf(resume)
}

private class HistoryWindow {
    var live: List<Entry> = emptyList()
    var earlier: EarlierMessages? = null
}

/** Scope the prefix and any outstanding requests to the live window they join. */
@Composable
internal fun rememberEarlierMessages(
    key: PaneKey,
    epoch: String?,
    live: Transcript?,
    fetch: suspend (epoch: String, before: Long) -> ChatHistoryPage,
): EarlierMessages? {
    val first = live?.takeIf { it.truncated }?.entries?.firstOrNull()?.id ?: return null
    if (epoch == null) return null
    val window = remember(key, epoch) { HistoryWindow() }
    val earlier = remember(window, first) {
        val prior = window.earlier
        if (prior == null || (!prior.loading && prior.history == ChatHistory())) {
            EarlierMessages()
        } else {
            prior.history.aligned(window.live, first)?.let { EarlierMessages(it, prior.loading) }
                ?: EarlierMessages()
        }
    }
    SideEffect {
        window.live = live.entries
        window.earlier = earlier
    }
    if (earlier.loading) {
        LaunchedEffect(earlier) {
            earlier.history = earlier.history.loadToPrompt(first) { before ->
                fetch(epoch, before)
            }
            earlier.loading = false
        }
    }
    return earlier
}

internal suspend fun FleetController.earlierPage(key: PaneKey, epoch: String, before: Long): ChatHistoryPage {
    val (client, token) = sessionFor(key.device)
    return try {
        client.chatHistory(key.pane, token, epoch, before)
    } catch (failure: RemoteStatusException) {
        if (failure.statusCode != 404) throw failure
        error("Update Sheprd on the computer to load older messages.")
    }
}

@Composable
internal fun EarlierMessages.Header(enabled: Boolean) {
    Column(Modifier.fillMaxWidth(), horizontalAlignment = Alignment.CenterHorizontally) {
        when (history.end) {
            ChatHistory.End.COMPLETE -> Unit
            ChatHistory.End.TRIMMED -> Text("Older messages are no longer available.", style = MaterialTheme.typography.bodySmall)
            ChatHistory.End.LIMIT -> Text("Open this chat on the computer to read further back.", style = MaterialTheme.typography.bodySmall)
            null -> {
                if (loading) LinearProgressIndicator()
                else history.failure?.let { Text(it, color = MaterialTheme.colorScheme.error) }
                SheprdButton(
                    text = when {
                        loading -> "Loading earlier messages…"
                        history.failure != null -> "Try again"
                        else -> "Load earlier messages"
                    },
                    onClick = { loading = true },
                    enabled = enabled && !loading,
                    role = ButtonRole.SECONDARY,
                    icon = Icons.Rounded.ArrowUpward,
                )
            }
        }
    }
}
