package org.sheprd.remote.ui.workspaces

import android.app.Application
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.compose.ui.test.assertIsDisplayed
import androidx.compose.ui.test.assertIsNotEnabled
import androidx.compose.ui.test.assertIsNotSelected
import androidx.compose.ui.test.assertIsSelected
import androidx.compose.ui.test.onNodeWithText
import androidx.compose.ui.test.performClick
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import org.sheprd.model.NewOptions
import org.sheprd.remote.ui.chat.component.composeRule
import org.sheprd.remote.ui.chat.component.declared

@RunWith(RobolectricTestRunner::class)
@Config(application = Application::class, sdk = [35], qualifiers = "w360dp-h800dp-xhdpi")
class BackendSegmentsTests {
    private val compose = composeRule()

    @get:Rule
    val rules = compose.declared()

    @Test
    fun oneTapSelectsAnAvailableBackendAndSendingLocksTheChoice() {
        val fallback = "Using Herdr 1 because Herdr 2 is unavailable on this computer."
        var preference by mutableStateOf<String?>(null)
        var enabled by mutableStateOf(true)
        var host by mutableStateOf(NewOptions(backends = listOf("tmux", "herdr-core")))
        compose.setContent {
            host.backend(preference)?.let { selected ->
                BackendSegments(host.offeredBackends, selected, enabled) { preference = it.wire }
            }
        }
        compose.onNodeWithText("Herdr").assertIsSelected()
        compose.onNodeWithText("Herdr 1").assertDoesNotExist()
        compose.onNodeWithText("tmux").assertIsDisplayed().performClick().assertIsSelected()
        compose.onNodeWithText("Herdr").assertIsNotSelected()
        compose.runOnIdle { host = NewOptions(backends = listOf("herdr", "herdr-core")) }
        compose.onNodeWithText("tmux").assertDoesNotExist()
        compose.onNodeWithText("Herdr").assertIsSelected()
        compose.onNodeWithText(fallback).assertDoesNotExist()
        compose.runOnIdle { host = NewOptions(backends = listOf("herdr")) }
        compose.onNodeWithText("Herdr").assertIsSelected()
        compose.onNodeWithText(fallback).assertIsDisplayed()
        compose.runOnIdle { enabled = false }
        compose.onNodeWithText("Herdr").assertIsNotEnabled()
        compose.runOnIdle { host = NewOptions(backends = listOf("herdr-core", "herdr")) }
        compose.onNodeWithText("Herdr").assertIsSelected()
        compose.onNodeWithText(fallback).assertDoesNotExist()
    }
}
