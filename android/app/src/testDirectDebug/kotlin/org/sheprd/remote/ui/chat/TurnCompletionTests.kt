package org.sheprd.remote.ui.chat

import android.app.Application
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.layout.padding
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.ui.Modifier
import androidx.compose.ui.test.*
import androidx.compose.ui.unit.dp
import org.junit.Assert.*
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode
import org.sheprd.model.*
import org.sheprd.remote.ui.chat.component.composeRule
import org.sheprd.remote.ui.chat.component.declared
import org.sheprd.remote.ui.chat.component.shoot
import org.sheprd.remote.ui.theme.SheprdTheme

@RunWith(RobolectricTestRunner::class)
@GraphicsMode(GraphicsMode.Mode.NATIVE)
@Config(application = Application::class, sdk = [35], qualifiers = "w360dp-h800dp-xhdpi")
class TurnCompletionTests {
    private val compose = composeRule()
    @get:Rule val rules = compose.declared()

    private fun tool(id: String) = EntryKind.ToolEntry(id, status = ToolStatus.COMPLETED, title = "Read $id")
    private val summary = EntryKind.TurnEntry(453_000, TurnEnd.DONE,
        tokens = Tokens(input = 100, output = 350, total = 450), endedMs = 1_796_303_580_000)

    @Test fun disclosureAndStepsKeepTheCorrectResponse() {
        val rows = flattenChatTurns(listOf(
            Entry(1, tool("earlier")), Entry(2, summary), Entry(3, EntryKind.User("Check the manifest")),
            Entry(4, tool("manifest")), Entry(5, EntryKind.User("Also check the lockfile")),
            Entry(6, tool("lockfile")), Entry(7, summary), Entry(8, tool("next")),
        ), false).filterIsInstance<ChatListItem.TurnFooter>()
        assertEquals(listOf(2L, 7L), rows.map { it.turnId })
        val footer = rows.last()
        assertEquals(listOf("manifest", "lockfile"), footer.steps.map { it.callId })
        var opened = false
        compose.setContent {
            SheprdTheme(appearance = AppAppearance.DARK) {
                Surface {
                    LazyColumn(Modifier.height(330.dp).padding(16.dp)) {
                        item { Spacer(Modifier.height(176.dp)) }
                        item { Text("No checkout edits, builds, signing, disk images, guest activity or duplicate 9j9 work.") }
                        item { TurnCompletion(footer.summary, footer.steps) { opened = true } }
                    }
                }
            }
        }
        val heading = compose.onNodeWithText("Finished in 7m 33s")
        compose.onNodeWithText("View 2 steps").assertDoesNotExist()
        compose.shoot("turn-compact")
        heading.performClick()
        compose.onNodeWithText("→", substring = true).assertIsDisplayed()
        compose.onNodeWithText("450 tokens").assertIsDisplayed()
        compose.onNodeWithText("Review changes").assertIsDisplayed()
        compose.shoot("turn-expanded")
        compose.onNodeWithText("View 2 steps").performClick()
        compose.onNodeWithText("Read manifest").assertIsDisplayed()
        compose.onNodeWithText("Read lockfile").assertIsDisplayed()
        compose.onNodeWithText("Read earlier").assertDoesNotExist()
        compose.onNodeWithText("Done").performClick()
        compose.onNodeWithText("Review changes").performClick()
        assertTrue(opened)
        heading.performClick()
        compose.onNodeWithText("View 2 steps").assertDoesNotExist()
    }

    @Test fun olderResponsesWithoutDetailsHaveNoDisclosure() {
        compose.setContent {
            SheprdTheme(appearance = AppAppearance.LIGHT) {
                Column {
                    TurnCompletion(EntryKind.TurnEntry(12_000, TurnEnd.FAILED), emptyList())
                    TurnCompletion(EntryKind.TurnEntry(4_140_000, TurnEnd.CANCELLED), emptyList())
                }
            }
        }
        compose.onNodeWithText("Failed after 12s").assertHasNoClickAction()
        compose.onNodeWithText("Cancelled after 1h 9m").assertHasNoClickAction()
    }

    @Test fun reviewCardStacksAboveTurnCompletionAndActions() {
        val patch = """
            diff --git a/src/App.kt b/src/App.kt
            --- a/src/App.kt
            +++ b/src/App.kt
            @@ -1,2 +1,3 @@
             fun main() {
            -    println("old")
            +    println("new")
            +    println("more")
             }
        """.trimIndent()
        val done = summary.copy(patch = patch)
        val entries = listOf(
            Entry(1, EntryKind.User("Update main")),
            Entry(2, tool("edit")),
            Entry(3, EntryKind.Agent("Updated main.")),
            Entry(4, done),
        )
        val footer = flattenChatTurns(entries, false).filterIsInstance<ChatListItem.TurnFooter>().single()
        assertNotNull(footer.point)
        val transcript = Transcript(agent = "codex", entries = entries, session = SessionInfo(id = "session-1"))
        val key = PaneKey("device-1", "pane-1")
        var opened = false
        compose.setContent {
            SheprdTheme(appearance = AppAppearance.LIGHT) {
                Surface {
                    LazyColumn(Modifier.height(360.dp).padding(16.dp)) {
                        item {
                            TurnReviewCard(footer, entries, open = { opened = true }) { completion ->
                                ResponseActions(footer.point, key, transcript, true, onFork = {}, content = completion)
                            }
                        }
                    }
                }
            }
        }
        compose.waitUntil(timeoutMillis = 5_000) {
            compose.onAllNodesWithText("Review changes").fetchSemanticsNodes().isNotEmpty()
        }
        val reviewCard = compose.onNodeWithText("Review changes")
        val completion = compose.onNodeWithText("Finished in 7m 33s")
        val actions = compose.onNodeWithContentDescription("Response actions")
        reviewCard.assertIsDisplayed()
        completion.assertIsDisplayed()
        actions.assertIsDisplayed()

        val cardBounds = reviewCard.getUnclippedBoundsInRoot()
        val completionBounds = completion.getUnclippedBoundsInRoot()
        val actionsBounds = actions.getUnclippedBoundsInRoot()
        assertTrue(
            "Review changes card ($cardBounds) must sit above TurnCompletion ($completionBounds)",
            cardBounds.bottom <= completionBounds.top,
        )
        assertTrue(
            "Response actions ($actionsBounds) must sit below Review changes card ($cardBounds)",
            actionsBounds.top >= cardBounds.bottom,
        )
        assertTrue(
            "Review changes card ($cardBounds) should span above Response actions ($actionsBounds)",
            cardBounds.right > actionsBounds.left,
        )
        compose.shoot("turn-review-footer")

        completion.performClick()
        compose.onNodeWithText("450 tokens").assertIsDisplayed()
        compose.shoot("turn-review-footer-expanded")
        val expandedActionsBounds = actions.getUnclippedBoundsInRoot()
        assertEquals(
            "Response actions button should stay top-aligned with the heading when expanded",
            actionsBounds.top.value,
            expandedActionsBounds.top.value,
            1f,
        )
        reviewCard.performClick()
        assertTrue(opened)
    }
}
