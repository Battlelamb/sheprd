package org.sheprd.remote.ui.chat

import android.app.Application
import android.content.ClipboardManager
import androidx.compose.ui.test.click
import androidx.compose.ui.test.longClick
import androidx.compose.ui.test.onNodeWithText
import androidx.compose.ui.test.performClick
import androidx.compose.ui.test.performTouchInput
import org.junit.Assert.assertEquals
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import org.sheprd.remote.ui.chat.component.composeRule
import org.sheprd.remote.ui.chat.component.declared

@RunWith(RobolectricTestRunner::class)
@Config(application = Application::class, sdk = [35])
class ChatPromptTests {
    private val compose = composeRule()
    @get:Rule val rules = compose.declared()

    @Test fun onlyHoldingOffersToCopyTheWholePrompt() {
        val prompt = "Review this\n  and `that`"
        compose.setContent { ChatPrompt(prompt) }
        compose.onNodeWithText(prompt).performTouchInput { click() }
        compose.onNodeWithText("Copy prompt").assertDoesNotExist()

        compose.onNodeWithText(prompt).performTouchInput { longClick() }
        compose.onNodeWithText("Copy prompt").performClick()
        compose.onNodeWithText("Copy prompt").assertDoesNotExist()
        val clipboard = compose.activity.getSystemService(ClipboardManager::class.java)
        assertEquals(prompt, clipboard?.primaryClip?.getItemAt(0)?.text?.toString())
    }
}
