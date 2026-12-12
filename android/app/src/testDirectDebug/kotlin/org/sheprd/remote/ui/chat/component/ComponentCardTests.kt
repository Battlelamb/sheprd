package org.sheprd.remote.ui.chat.component

import android.app.Application
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.Text
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.SemanticsActions
import androidx.compose.ui.semantics.SemanticsProperties
import androidx.compose.ui.test.SemanticsMatcher
import androidx.compose.ui.test.assert
import androidx.compose.ui.test.assertHeightIsAtLeast
import androidx.compose.ui.test.assertIsNotEnabled
import androidx.compose.ui.test.assertIsOff
import androidx.compose.ui.test.assertIsOn
import androidx.compose.ui.test.assertIsSelected
import androidx.compose.ui.test.assertTouchHeightIsEqualTo
import androidx.compose.ui.test.hasContentDescription
import androidx.compose.ui.test.hasSetTextAction
import androidx.compose.ui.test.hasText
import androidx.compose.ui.test.isToggleable
import androidx.compose.ui.test.onNodeWithContentDescription
import androidx.compose.ui.test.onNodeWithText
import androidx.compose.ui.test.performClick
import androidx.compose.ui.test.performScrollTo
import androidx.compose.ui.test.performSemanticsAction
import androidx.compose.ui.test.performTextInput
import androidx.compose.ui.unit.dp
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode
import org.sheprd.luau.Shown
import org.sheprd.model.Entry
import org.sheprd.model.EntryKind
import org.sheprd.model.PaneKey
import org.sheprd.remote.ui.chat.componentRows
import org.sheprd.remote.ui.chat.flattenChatTurns
import org.sheprd.remote.ui.chat.heldComponents
import org.sheprd.remote.ui.design.catalog.AgentViewsPage
import org.sheprd.remote.ui.theme.SheprdTheme

/** Taps and types in running components, as a person or TalkBack would. */
@RunWith(RobolectricTestRunner::class)
@GraphicsMode(GraphicsMode.Mode.NATIVE)
@Config(application = Application::class, sdk = [35], qualifiers = "w360dp-h1400dp-xhdpi")
class ComponentCardTests {
    private val compose = composeRule()

    @get:Rule
    val rules = compose.declared()

    private val key = ComponentKey(PaneKey("a", "b"), "1")
    private var sent: String? = null
    private var opened: String? = null
    private val store = ComponentStore { _, text -> sent = text }
    private var source by mutableStateOf("")
    private var visible by mutableStateOf(true)

    @After
    fun close() = store.close()

    private fun show(with: String) {
        source = with
        compose.setContent {
            SheprdTheme {
                Column { if (visible) ComponentFenceCard(store, key, source, onOpenLink = { opened = it }) { Text("the code") } }
            }
        }
        settle()
    }

    private fun settle() = compose.awaits { store.slot(key, source)?.let { !it.busy && it.shown != Shown.Starting } == true }

    private fun role(role: Role) = SemanticsMatcher.expectValue(SemanticsProperties.Role, role)

    @Test
    fun aRowTicksAndTheButtonCountsIt() {
        show(TestComponents.MERGE)
        val row = compose.onNode(isToggleable() and hasContentDescription("#2157", substring = true))
        row.assertIsOff().assert(role(Role.Checkbox)).assertHeightIsAtLeast(48.dp)
        row.assert(hasContentDescription("PR #2157, Title Windows: install the update on quit, CI Failed, Time 26 min"))
        row.performClick()
        settle()
        row.assertIsOn()
        compose.onNodeWithText("Merge 3").assertExists()
    }

    @Test
    fun aTabFiltersAndReadsAsSelected() {
        show(TestComponents.MERGE)
        val failed = compose.onNode(hasText("Failed") and role(Role.Tab))
        failed.assertHeightIsAtLeast(48.dp).performClick()
        failed.assertIsSelected()
        settle()
        compose.onNodeWithContentDescription("#2101", substring = true).assertDoesNotExist()
        compose.onNodeWithContentDescription("#2157", substring = true).assertExists()
    }

    @Test
    fun whatIsTypedAndChosenReachesTheResult() {
        show(TestComponents.MERGE)
        compose.onNode(hasSetTextAction()).performTextInput("after lunch")
        compose.onNode(hasText("after lunch")).assertExists()
        compose.onNode(role(Role.DropdownList)).performClick()
        compose.onNodeWithText("Squash").performClick()
        settle()
        assertNull("only a button sends", sent)
        compose.onNodeWithText("Merge 2").performClick()
        compose.awaits { sent != null }
        assertEquals(
            "The component sent a result: \"Squash the picked pull requests\"\n```json\n{\"how\":\"Squash\",\"note\":\"after lunch\"}\n```",
            sent,
        )
    }

    @Test
    fun aFieldDropsAnEditTheComponentRefuses() {
        show(
            """
            local ui = require("@sheprd/ui")
            return sheprd.mod {
              init = function() return { port = "" } end,
              update = function(state, msg)
                if not string.find(msg.value, "%D") then state.port = msg.value end
                return state
              end,
              view = function(state) return ui.input { id = "port", value = state.port } end,
            }
            """,
        )
        compose.onNode(hasSetTextAction()).performTextInput("80")
        settle()
        compose.onNode(hasText("80")).assertExists()
        compose.onNode(hasSetTextAction()).performTextInput("x")
        settle()
        compose.waitForIdle()
        compose.onNode(hasText("80")).assertExists()
    }

    @Test
    fun controlsNameThemselves() {
        show(TestComponents.PLAIN)
        compose.onNodeWithContentDescription("More Jobs at once").assertTouchHeightIsEqualTo(48.dp).performClick()
        settle()
        compose.onNodeWithContentDescription("Jobs at once").assert(SemanticsMatcher.expectValue(SemanticsProperties.StateDescription, "3"))
        compose.onNodeWithContentDescription("Refresh").assert(role(Role.Button)).assertTouchHeightIsEqualTo(48.dp)
        val notify = compose.onNode(isToggleable() and hasText("Notify when it ends"))
        notify.assertIsOn().performClick()
        settle()
        notify.assertIsOff()
        compose.onNodeWithText("Read the docs").performClick()
        assertEquals("https://sheprd.org/docs", opened)
    }

    @Test
    fun theCodeAndTheComponentTradePlaces() {
        show(TestComponents.MERGE)
        compose.onNodeWithText("Show code").performClick()
        compose.onNodeWithText("the code").assertExists()
        compose.onNodeWithText("Merge 2").assertDoesNotExist()
        compose.onNodeWithText("Run component").performClick()
        compose.onNodeWithText("Merge 2").assertExists()
    }

    @Test
    fun scrollingAwayKeepsItsStateAndANewSourceStartsOver() {
        show(TestComponents.MERGE)
        compose.onNodeWithContentDescription("#2157", substring = true).performClick()
        compose.onNode(hasSetTextAction()).performTextInput("kept")
        settle()
        visible = false
        compose.waitForIdle()
        compose.onNodeWithText("Merge 3").assertDoesNotExist()
        visible = true
        compose.onNodeWithText("Merge 3").assertExists()
        compose.onNodeWithText("kept").assertExists()
        source = TestComponents.MERGE + "-- changed"
        compose.waitForIdle()
        settle()
        compose.onNodeWithText("Merge 2").assertExists()
        compose.onNodeWithText("kept").assertDoesNotExist()
    }

    @Test
    fun aFailureSaysWhyAndRunsAgain() {
        show(
            """
            local ui = require("@sheprd/ui")
            return sheprd.mod {
              update = function(state, msg) error("no network") end,
              view = function() return ui.button { label = "Try", msg = "x" } end,
            }
            """.trimIndent(),
        )
        compose.onNodeWithText("Try").performClick()
        settle()
        compose.onNodeWithText("no network", substring = true).assertExists()
        compose.onNodeWithText("Run again").performClick()
        compose.waitForIdle()
        settle()
        compose.onNodeWithText("Try").assertExists()
    }

    @Test
    fun aDisabledButtonTakesNoTap() {
        show(TestComponents.MERGE)
        for (pr in listOf("#2101", "#2124")) {
            compose.onNodeWithContentDescription(pr, substring = true).performClick()
            settle()
        }
        compose.onNodeWithText("Merge 0").assertIsNotEnabled()
    }

    @Test
    fun theCatalogPageRunsTheFixtures() {
        compose.setContent { SheprdTheme { Column(Modifier.verticalScroll(rememberScrollState())) { AgentViewsPage() } } }
        compose.awaits { compose.onAllNodes(hasText("Nightly")).fetchSemanticsNodes().isNotEmpty() }
        compose.onNodeWithText("Nightly").performScrollTo().assertExists()
    }

    @Test
    fun aNarrowRangeOfLargeNumbersSlides() {
        show(
            """
            local ui = require("@sheprd/ui")
            return sheprd.mod {
              init = function() return { at = 1700000000 } end,
              update = function(state, msg) state.at = msg.value return state end,
              view = function(state)
                return ui.column {
                  ui.slider { id = "at", label = "When", min = 1700000000, max = 1700000060, value = state.at },
                  ui.text("got " .. state.at),
                }
              end,
            }
            """.trimIndent(),
        )
        compose.onNode(SemanticsMatcher.keyIsDefined(SemanticsActions.SetProgress)).performSemanticsAction(SemanticsActions.SetProgress) { it(0.5f) }
        settle()
        compose.onNodeWithText("got 1700000030").assertExists()
    }

    @Test
    fun aClearedChatKeepsNoComponents() {
        val entries = listOf(Entry(1, EntryKind.User("go")), Entry(2, EntryKind.Agent("```sheprd-luau\nreturn 1\n```")))
        val items = flattenChatTurns(entries, promptsOnly = false)
        assertEquals(1, heldComponents(entries, items, promptsOnly = false)?.size)
        assertEquals("cleared", emptySet<String>(), heldComponents(emptyList(), items, promptsOnly = false))
        assertEquals("cleared, filtered", emptySet<String>(), heldComponents(emptyList(), emptyList(), promptsOnly = true))
        assertNull("not loaded", heldComponents(null, emptyList(), promptsOnly = false))
        assertNull("not laid out", heldComponents(entries, emptyList(), promptsOnly = false))
        assertNull("only filtered", heldComponents(entries, flattenChatTurns(entries, promptsOnly = true), promptsOnly = true))
    }

    @Test
    fun onlyClosedComponentFencesAreRows() {
        fun rows(text: String) =
            componentRows(flattenChatTurns(listOf(Entry(1, EntryKind.User("go")), Entry(2, EntryKind.Agent(text))), promptsOnly = false))
        assertEquals(1, rows("Here\n\n```sheprd-luau\nreturn 1\n```").size)
        assertEquals(0, rows("Here\n\n```sheprd-luau\nreturn 1").size)
        assertEquals(0, rows("Here\n\n```luau\nreturn 1\n```").size)
    }
}
