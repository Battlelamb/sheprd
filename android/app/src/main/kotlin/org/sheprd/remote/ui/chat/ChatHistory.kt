package org.sheprd.remote.ui.chat

import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.lazy.LazyListState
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
import androidx.compose.runtime.produceState
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext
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
    var manualLoading by mutableStateOf(resume)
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
    promptsOnly: Boolean = false,
    enabled: Boolean = true,
    fetch: suspend (epoch: String, before: Long) -> ChatHistoryPage,
): EarlierMessages? {
    val first = live?.takeIf { it.truncated }?.entries?.firstOrNull()?.id ?: return null
    if (epoch == null) return null
    val window = remember(key, epoch) { HistoryWindow() }
    val earlier = remember(window, first) {
        val prior = window.earlier
        if (prior == null || (!prior.manualLoading && prior.history == ChatHistory())) {
            EarlierMessages()
        } else {
            prior.history.aligned(window.live, first)?.let { EarlierMessages(it, prior.manualLoading) }
                ?: EarlierMessages()
        }
    }
    SideEffect {
        window.live = live.entries
        window.earlier = earlier
        if (promptsOnly) earlier.manualLoading = false
    }
    if (promptsOnly && enabled && earlier.history.failure == null) {
        // Toggling off, disconnecting or replacing the window cancels the scan.
        LaunchedEffect(earlier) {
            while (earlier.history.endFor(true) == null) {
                earlier.history = earlier.history.loadPage(first) { before -> fetch(epoch, before) }
                if (earlier.history.failure != null) break
            }
        }
    } else if (!promptsOnly && earlier.manualLoading) {
        LaunchedEffect(earlier) {
            earlier.history = earlier.history.loadToPrompt(first) { before ->
                fetch(epoch, before)
            }
            earlier.manualLoading = false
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
internal fun EarlierMessages.Header(enabled: Boolean, promptsOnly: Boolean = false) {
    Column(Modifier.fillMaxWidth(), horizontalAlignment = Alignment.CenterHorizontally) {
        when (history.endFor(promptsOnly)) {
            ChatHistory.End.COMPLETE -> Unit
            ChatHistory.End.TRIMMED -> Text("Older messages are no longer available.", style = MaterialTheme.typography.bodySmall)
            ChatHistory.End.LIMIT -> Text("Open this chat on the computer to read further back.", style = MaterialTheme.typography.bodySmall)
            null -> {
                if (promptsOnly && history.failure == null) {
                    if (enabled) LinearProgressIndicator()
                    Text(if (enabled) "Loading older prompts…" else "Reconnect to load older prompts.")
                    return@Column
                }
                if (manualLoading) LinearProgressIndicator()
                else history.failure?.let { Text(it, color = MaterialTheme.colorScheme.error) }
                SheprdButton(
                    text = when {
                        manualLoading -> "Loading earlier messages…"
                        history.failure != null -> "Try again"
                        else -> "Load earlier messages"
                    },
                    onClick = {
                        // Clearing a failure re-enables the automatic scan only while filtered.
                        history = history.copy(failure = null)
                        manualLoading = !promptsOnly
                    },
                    enabled = enabled && !manualLoading,
                    role = ButtonRole.SECONDARY,
                    icon = Icons.Rounded.ArrowUpward,
                )
            }
        }
    }
}

@Composable
internal fun rememberChatRows(
    fleet: FleetController,
    key: PaneKey,
    listState: LazyListState,
    displayed: List<Entry>,
    promptsOnly: Boolean,
    oldest: Long?,
    headerCount: Int,
): List<ChatListItem> {
    // Split turns and parse Markdown blocks off the UI thread so streaming multi-MB transcripts
    // never block frames, and flatten into per-block LazyColumn items for silky 120Hz scrolling.
    val rendered by produceState<Pair<List<ChatListItem>, Long?>>(emptyList<ChatListItem>() to null, displayed, promptsOnly, oldest) {
        val rows = withContext(Dispatchers.Default) { flattenChatTurns(displayed, promptsOnly) }
        value = rows to oldest
    }
    val (flatItems, oldestLoaded) = rendered
    var lastLoaded by remember(key) { mutableStateOf<Long?>(null) }
    var jumpedInitially by remember(key) { mutableStateOf(false) }

    LaunchedEffect(flatItems.size, oldestLoaded) {
        // Prepends are reading history, even when a short list is close to the live tail.
        val prepended = oldestLoaded != null && oldestLoaded != lastLoaded
        lastLoaded = oldestLoaded
        if (prepended) {
            jumpedInitially = true
            return@LaunchedEffect
        }
        val jump = fleet.responseJump?.takeIf { it.first == key }
        if (jump != null && flatItems.isNotEmpty()) {
            val index = flatItems.indexOfFirst { it is ChatListItem.TurnFooter && it.point?.through == jump.second }
            if (index >= 0) {
                jumpedInitially = true
                listState.scrollToItem(headerCount + (index - 1).coerceAtLeast(0))
                fleet.responseJump = null
                return@LaunchedEffect
            }
        }
        if (flatItems.isNotEmpty()) {
            val target = (listState.layoutInfo.totalItemsCount - 1).coerceAtLeast(flatItems.lastIndex + headerCount)
            if (!jumpedInitially) {
                jumpedInitially = true
                listState.scrollToItem(target)
            } else {
                val lastVisible = listState.layoutInfo.visibleItemsInfo.lastOrNull()?.index ?: 0
                if (target - lastVisible <= 4) {
                    listState.animateScrollToItem(target)
                }
            }
        }
    }
    return flatItems
}
