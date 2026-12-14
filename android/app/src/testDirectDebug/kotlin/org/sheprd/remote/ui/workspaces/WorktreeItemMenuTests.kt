package org.sheprd.remote.ui.workspaces

import android.app.Application
import androidx.compose.foundation.layout.Column
import androidx.compose.material3.Surface
import androidx.compose.ui.test.assertIsDisplayed
import androidx.compose.ui.test.onNodeWithText
import androidx.compose.ui.test.performClick
import kotlinx.coroutines.CompletableDeferred
import org.junit.Assert.assertEquals
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import org.sheprd.github.WorktreeItem
import org.sheprd.remote.ui.chat.component.composeRule
import org.sheprd.remote.ui.chat.component.declared

@RunWith(RobolectricTestRunner::class)
@Config(application = Application::class, sdk = [35], qualifiers = "w360dp-h800dp-xhdpi")
class WorktreeItemMenuTests {
    private val compose = composeRule()

    @get:Rule
    val rules = compose.declared()

    @Test
    fun retryRecoversFromMissingCredentialsAndNetworkErrorsWithoutLeavingTheForm() {
        var attempts = 0
        val response = CompletableDeferred<List<WorktreeItem>>()
        val issue = WorktreeItem("#42 Fix sync", "42-fix-sync", null)
        var selected: WorktreeItem? = null
        compose.setContent {
            Surface {
                Column {
                    WorktreeItemMenu("Issue", null, true, load = {
                        when (++attempts) {
                            1 -> null
                            2 -> error("Offline")
                            else -> response.await()
                        }
                    }, select = { selected = it })
                }
            }
        }
        compose.onNodeWithText("Sign in to GitHub to see this repository.").assertIsDisplayed()
        compose.onNodeWithText("Retry").performClick()
        compose.onNodeWithText("Could not load items from GitHub.").assertIsDisplayed()
        compose.onNodeWithText("Retry").performClick()
        compose.onNodeWithText("Retry").assertDoesNotExist()
        compose.onNodeWithText("Could not load items from GitHub.").assertDoesNotExist()
        compose.runOnIdle { response.complete(listOf(issue)) }
        compose.onNodeWithText("Choose").performClick()
        compose.onNodeWithText(issue.label).performClick()
        compose.runOnIdle {
            assertEquals(3, attempts)
            assertEquals(issue, selected)
        }
    }
}
