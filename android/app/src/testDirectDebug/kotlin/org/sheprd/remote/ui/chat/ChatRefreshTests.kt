package org.sheprd.remote.ui.chat

import android.app.Application
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.LazyListState
import androidx.compose.material3.Text
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.compose.ui.test.assertIsDisplayed
import androidx.compose.ui.test.onNodeWithContentDescription
import androidx.compose.ui.test.onNodeWithTag
import androidx.compose.ui.test.onNodeWithText
import org.junit.Assert.assertEquals
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import org.sheprd.remote.data.MachineLinkState
import org.sheprd.remote.ui.chat.component.composeRule
import org.sheprd.remote.ui.chat.component.declared

@RunWith(RobolectricTestRunner::class)
@Config(application = Application::class, sdk = [35])
class ChatRefreshTests {
    private val compose = composeRule()
    @get:Rule val rules = compose.declared()

    @Test fun indicatorStaysAboveScrolledContentAndYieldsToErrors() {
        val list = LazyListState(firstVisibleItemIndex = 50)
        var refreshing by mutableStateOf(true)
        var problem by mutableStateOf<String?>(null)
        var status by mutableStateOf(MachineLinkState.ONLINE)
        compose.setContent {
            Column {
                ChatRefreshIndicator(status, refreshing, problem)
                LazyColumn(modifier = androidx.compose.ui.Modifier.weight(1f), state = list) { items(100) { Text("Message $it") } }
                ChatLinkBanner(status, "Studio") {}
            }
        }
        compose.onNodeWithContentDescription("Updating chat").assertIsDisplayed()
        compose.onNodeWithText("Message 50").assertIsDisplayed()
        compose.runOnIdle { refreshing = false }
        compose.onNodeWithTag("chat-refresh").assertDoesNotExist()
        compose.runOnIdle {
            assertEquals(50, list.firstVisibleItemIndex)
            refreshing = true
            problem = "Couldn't refresh chat"
        }
        compose.onNodeWithText("Couldn't refresh chat").assertIsDisplayed()
        compose.onNodeWithTag("chat-refresh").assertDoesNotExist()
        compose.runOnIdle { status = MachineLinkState.REVOKED }
        compose.onNodeWithTag("chat-link-banner").assertIsDisplayed()
        compose.onNodeWithText("Couldn't refresh chat").assertDoesNotExist()
        compose.onNodeWithText("Message 50").assertIsDisplayed()
    }
}
