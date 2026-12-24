package org.sheprd.remote.ui.chat

import android.app.Application
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.padding
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.mutableStateOf
import androidx.compose.ui.Modifier
import androidx.compose.ui.test.onNodeWithText
import androidx.compose.ui.test.performClick
import kotlinx.coroutines.awaitCancellation
import org.junit.Assert.assertEquals
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode
import org.sheprd.model.AppAppearance
import org.sheprd.model.ChatHistoryPage
import org.sheprd.model.Entry
import org.sheprd.model.EntryKind
import org.sheprd.model.PaneKey
import org.sheprd.model.Transcript
import org.sheprd.remote.ui.chat.component.composeRule
import org.sheprd.remote.ui.chat.component.declared
import org.sheprd.remote.ui.chat.component.shoot
import org.sheprd.remote.ui.design.Tokens
import org.sheprd.remote.ui.theme.SheprdTheme

@RunWith(RobolectricTestRunner::class)
@GraphicsMode(GraphicsMode.Mode.NATIVE)
@Config(application = Application::class, sdk = [35], qualifiers = "w360dp-h300dp-xhdpi")
class ChatHistoryShots {
    private val compose = composeRule()

    @get:Rule
    val rules = compose.declared()

    @Test fun oneTapReachesThePrompt() {
        val live = Transcript(agent = "Claude", truncated = true,
            entries = listOf(Entry(3, EntryKind.Agent("The recording is ready to review."))))
        val requests = mutableListOf<Long>()
        val prompt = "Record a short walkthrough of the app."
        compose.setContent {
            SheprdTheme(appearance = AppAppearance.LIGHT) {
                val earlier = rememberEarlierMessages(PaneKey("device", "chat"), "epoch", live) { _, before ->
                    requests += before
                    val kind = if (before == 3L) EntryKind.Agent("Recording the walkthrough.") else EntryKind.User(prompt)
                    ChatHistoryPage(listOf(Entry(before - 1, kind)), hasMore = true, trimmed = false)
                }!!
                Surface(Modifier.fillMaxSize()) {
                    Column(Modifier.padding(Tokens.Space.l), verticalArrangement = Arrangement.spacedBy(Tokens.Space.m)) {
                        earlier.Header(enabled = true)
                        for (entry in earlier.history.entries + live.entries) {
                            when (val kind = entry.kind) {
                                is EntryKind.User -> ChatPrompt(kind.text)
                                is EntryKind.Agent -> Text(kind.text)
                                else -> Unit
                            }
                        }
                    }
                }
            }
        }
        compose.shoot("android-history-start")
        compose.onNodeWithText("Load earlier messages").performClick()
        compose.onNodeWithText(prompt).assertExists()
        assertEquals(listOf(3L, 2L), requests)
        compose.shoot("android-history-loaded")
    }

    @Test fun filterLoadsEveryPromptWithoutTappingFromAReplyOnlyTail() {
        val live = Transcript(agent = "Claude", truncated = true,
            entries = listOf(Entry(4, EntryKind.Agent("working"))))
        val requests = mutableListOf<Long>()
        compose.setContent {
            val earlier = rememberEarlierMessages(PaneKey("device", "chat"), "epoch", live, promptsOnly = true) { _, before ->
                requests += before
                val kind = if (before == 3L) EntryKind.Agent("reply") else EntryKind.User("prompt")
                ChatHistoryPage(listOf(Entry(before - 1, kind)), hasMore = before > 2, trimmed = false)
            }!!
            Text(earlier.history.entries.map { it.id }.joinToString())
        }
        compose.onNodeWithText("1, 2, 3").assertExists()
        assertEquals(listOf(4L, 3L, 2L), requests)
    }

    @Test fun turningOffFilterDuringRetryCancelsWithoutStartingAManualLoad() {
        val live = Transcript(agent = "Claude", truncated = true,
            entries = listOf(Entry(3, EntryKind.Agent("working"))))
        val filtered = mutableStateOf(true)
        val requests = mutableListOf<Long>()
        var cancelled = false
        compose.setContent {
            SheprdTheme(appearance = AppAppearance.LIGHT) {
                val earlier = rememberEarlierMessages(PaneKey("device", "chat"), "epoch", live, filtered.value) { _, before ->
                    requests += before
                    if (requests.size == 1) error("offline")
                    try {
                        awaitCancellation()
                    } finally {
                        cancelled = true
                    }
                }!!
                earlier.Header(enabled = true, promptsOnly = filtered.value)
            }
        }
        compose.onNodeWithText("Try again").performClick()
        compose.runOnIdle {
            assertEquals(listOf(3L, 3L), requests)
            filtered.value = false
        }
        compose.runOnIdle {
            assertEquals(true, cancelled)
            assertEquals(listOf(3L, 3L), requests)
        }
        compose.onNodeWithText("Load earlier messages").assertExists()
    }
}
