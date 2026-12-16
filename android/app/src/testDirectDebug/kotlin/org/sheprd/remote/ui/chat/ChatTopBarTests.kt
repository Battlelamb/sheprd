package org.sheprd.remote.ui.chat

import android.app.Application
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.width
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.Computer
import androidx.compose.material.icons.filled.FilterList
import androidx.compose.material.icons.filled.Layers
import androidx.compose.material.icons.filled.Smartphone
import androidx.compose.material.icons.filled.Tune
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.Surface
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.test.assertHasNoClickAction
import androidx.compose.ui.test.assertHeightIsAtLeast
import androidx.compose.ui.test.assertIsDisplayed
import androidx.compose.ui.test.assertWidthIsAtLeast
import androidx.compose.ui.test.getUnclippedBoundsInRoot
import androidx.compose.ui.test.onNodeWithTag
import androidx.compose.ui.test.onNodeWithText
import androidx.compose.ui.test.performClick
import androidx.compose.ui.unit.dp
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode
import org.sheprd.model.AppAppearance
import org.sheprd.model.Home
import org.sheprd.remote.ui.chat.component.composeRule
import org.sheprd.remote.ui.chat.component.declared
import org.sheprd.remote.ui.chat.component.shoot
import org.sheprd.remote.ui.design.Tokens
import org.sheprd.remote.ui.theme.SheprdTheme

@RunWith(RobolectricTestRunner::class)
@GraphicsMode(GraphicsMode.Mode.NATIVE)
@Config(application = Application::class, sdk = [35], qualifiers = "w360dp-h720dp-xhdpi")
class ChatTopBarTests {
    private val compose = composeRule()
    @get:Rule val rules = compose.declared()

    @Test fun workspaceLivesInToolbarAbovePromptRibbon() {
        val title = "Ensure your changes and screenshots appear in the PR description"
        val workspace = Home.Workspace("w1", "This is totally not what I expect when opening the chat", cwd = "/project")
        var opened: Home.Workspace? = null
        var expanded by mutableStateOf(false)
        var appearance by mutableStateOf(AppAppearance.LIGHT)
        compose.setContent {
            SheprdTheme(appearance = appearance) {
                Surface {
                    Column {
                        ChatTopBar(
                            title = title,
                            promptOpen = expanded,
                            onTogglePrompt = { expanded = !expanded },
                            answering = false,
                            running = 0,
                            workspace = workspace,
                            onOpenWorkspace = { opened = it },
                            onBack = {},
                            subtitle = "Claude · Opus 5.5 · Default",
                        ) {
                            for (icon in listOf(Icons.Default.FilterList, Icons.Default.Layers, Icons.Default.Tune)) {
                                IconButton(onClick = {}) { Icon(icon, contentDescription = null) }
                            }
                        }
                    }
                }
            }
        }
        val workspacePill = compose.onNodeWithTag("chat-workspace-pill")
        val prompt = compose.onNodeWithTag("chat-prompt-title")
        workspacePill.assertIsDisplayed().assertHeightIsAtLeast(Tokens.Size.tapTargetAndroid)
        prompt.assertIsDisplayed().assertHeightIsAtLeast(Tokens.Size.tapTargetAndroid)
        // Matches iOS: workspace in the top bar, prompt title ribbon below it.
        assertTrue(
            "Workspace link must sit above the prompt title ribbon to match iOS",
            workspacePill.getUnclippedBoundsInRoot().top < prompt.getUnclippedBoundsInRoot().top,
        )
        compose.shoot("chat-workspace")
        appearance = AppAppearance.DARK
        compose.shoot("chat-workspace-dark")

        workspacePill.performClick()
        assertEquals(workspace, opened)
        assertEquals(false, expanded)

        opened = null
        prompt.performClick()
        assertEquals(true, expanded)
        assertNull(opened)
    }

    @Test fun namedChatRibbonOpensSessionAndTogglesFavorite() {
        val workspace = Home.Workspace("w1", "sheprd", cwd = "/project")
        var openedWorkspace: Home.Workspace? = null
        var openedSession = 0
        var favorite by mutableStateOf(false)
        compose.setContent {
            SheprdTheme(appearance = AppAppearance.LIGHT) {
                Surface {
                    ChatTopBar(
                        title = "Review",
                        promptOpen = null,
                        onTogglePrompt = {},
                        answering = false,
                        running = 0,
                        workspace = workspace,
                        onOpenWorkspace = { openedWorkspace = it },
                        onBack = {},
                        subtitle = "Claude · Opus 5.5",
                        onOpenSession = { openedSession += 1 },
                        isFavorite = favorite,
                        onToggleFavorite = { favorite = !favorite },
                    ) {}
                }
            }
        }
        val workspacePill = compose.onNodeWithTag("chat-workspace-pill")
        val sessionRibbon = compose.onNodeWithTag("chat-session-title")
        assertTrue(workspacePill.getUnclippedBoundsInRoot().top < sessionRibbon.getUnclippedBoundsInRoot().top)
        compose.shoot("chat-named")

        sessionRibbon.performClick()
        assertEquals(1, openedSession)
        assertNull(openedWorkspace)

        compose.onNodeWithTag("chat-favorite-button").performClick()
        assertEquals(true, favorite)
        assertEquals(1, openedSession)

        workspacePill.performClick()
        assertEquals(workspace, openedWorkspace)
    }

    @Test fun narrowBarFoldsOverflowActionsToKeepWorkspaceReadable() {
        val workspace = Home.Workspace("w1", "sheprd-mobile-workspace", cwd = "/project")
        var devicesOpened = 0
        var displayToggled = 0
        var filterToggled = 0
        val extras = listOf(
            ChatBarAction(
                label = "Devices (2)",
                menuIcon = { Icon(Icons.Default.Smartphone, contentDescription = null) },
                toolbarButton = { IconButton(onClick = { devicesOpened += 1 }) { Icon(Icons.Default.Smartphone, contentDescription = "Devices") } },
                onClick = { devicesOpened += 1 },
            ),
            ChatBarAction(
                label = "Show studio",
                menuIcon = { Icon(Icons.Default.Computer, contentDescription = null) },
                toolbarButton = { IconButton(onClick = { displayToggled += 1 }) { Icon(Icons.Default.Computer, contentDescription = "Show studio") } },
                onClick = { displayToggled += 1 },
            ),
            ChatBarAction(
                label = "Prompts only",
                menuIcon = { Icon(Icons.Default.FilterList, contentDescription = null) },
                toolbarButton = { IconButton(onClick = { filterToggled += 1 }) { Icon(Icons.Default.FilterList, contentDescription = "Prompts only") } },
                onClick = { filterToggled += 1 },
            ),
        )
        compose.setContent {
            SheprdTheme(appearance = AppAppearance.LIGHT) {
                Surface(modifier = Modifier.width(320.dp)) {
                    ChatTopBar(
                        title = "Narrow chat prompt",
                        promptOpen = false,
                        onTogglePrompt = {},
                        answering = false,
                        running = 0,
                        workspace = workspace,
                        onOpenWorkspace = {},
                        onBack = {},
                        overflowActions = extras,
                        pinnedActionCount = 2,
                    ) {
                        IconButton(onClick = {}) { Icon(Icons.Default.Layers, contentDescription = "Activity") }
                        IconButton(onClick = {}) { Icon(Icons.Default.Tune, contentDescription = "Session") }
                    }
                }
            }
        }
        compose.onNodeWithTag("chat-workspace-pill")
            .assertIsDisplayed()
            .assertWidthIsAtLeast(100.dp)
        compose.onNodeWithTag("chat-bar-more").assertIsDisplayed().performClick()
        compose.onNodeWithText("Devices (2)").assertIsDisplayed().performClick()
        assertEquals(1, devicesOpened)
        assertEquals(0, displayToggled)
        assertEquals(0, filterToggled)
    }

    @Test fun expandedPromptKeepsLiveWorkIndicatorsVisible() {
        var expanded by mutableStateOf(false)
        compose.mainClock.autoAdvance = false
        compose.setContent {
            SheprdTheme(appearance = AppAppearance.LIGHT) {
                Surface {
                    ChatTopBar(
                        title = "Fix the flaky test",
                        promptOpen = expanded,
                        onTogglePrompt = { expanded = !expanded },
                        answering = true,
                        running = 2,
                        workspace = Home.Workspace("w1", "sheprd", cwd = "/project"),
                        onOpenWorkspace = {},
                        onBack = {},
                        subtitle = "Claude · Opus 5.5 · Default",
                    ) {}
                }
            }
        }
        compose.mainClock.advanceTimeByFrame()
        compose.onNodeWithText("Claude · Opus 5.5 · Default").assertIsDisplayed()
        compose.onNodeWithTag("chat-working-orbit", useUnmergedTree = true).assertIsDisplayed()
        compose.onNodeWithText("2 running").assertIsDisplayed()

        compose.onNodeWithTag("chat-prompt-title").performClick()
        compose.mainClock.advanceTimeByFrame()
        assertEquals(true, expanded)
        compose.onNodeWithText("Claude · Opus 5.5 · Default").assertDoesNotExist()
        compose.onNodeWithTag("chat-working-orbit", useUnmergedTree = true).assertIsDisplayed()
        compose.onNodeWithText("2 running").assertIsDisplayed()
    }

    @Test fun namedChatWithoutWorkspaceHasNoNavigationLink() {
        compose.setContent {
            SheprdTheme(appearance = AppAppearance.DARK) {
                Column {
                    ChatTopBar(
                        title = "Review", promptOpen = null, onTogglePrompt = {},
                        answering = false, running = 0, workspace = null, onOpenWorkspace = {}, onBack = null,
                    ) {}
                }
            }
        }
        compose.onNodeWithText("Review").assertHasNoClickAction()
        compose.onNodeWithTag("chat-workspace-pill").assertDoesNotExist()
    }
}
