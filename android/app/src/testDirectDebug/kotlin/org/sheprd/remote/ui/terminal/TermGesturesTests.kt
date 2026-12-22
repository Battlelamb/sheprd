package org.sheprd.remote.ui.terminal

import android.app.Application
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.layout.onSizeChanged
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.semantics.SemanticsActions
import androidx.compose.ui.semantics.SemanticsProperties
import androidx.compose.ui.test.SemanticsMatcher
import androidx.compose.ui.test.assert
import androidx.compose.ui.test.assertIsSelected
import androidx.compose.ui.test.click
import androidx.compose.ui.test.doubleClick
import androidx.compose.ui.test.onNodeWithContentDescription
import androidx.compose.ui.test.onNodeWithTag
import androidx.compose.ui.test.performTouchInput
import androidx.compose.ui.test.pinch
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode
import org.sheprd.model.AppFont
import org.sheprd.model.TermScreen
import org.sheprd.remote.ui.chat.component.composeRule
import org.sheprd.remote.ui.chat.component.declared
import org.sheprd.remote.ui.design.TermJoystickKey
import org.sheprd.terminal.TermInput
import org.sheprd.terminal.TermJoystick
import org.sheprd.terminal.TermModifierTaps
import org.sheprd.terminal.TermStop
import org.sheprd.terminal.TermThemes

@RunWith(RobolectricTestRunner::class)
@GraphicsMode(GraphicsMode.Mode.NATIVE)
@Config(application = Application::class, sdk = [35], qualifiers = "w360dp-h890dp-xhdpi")
class TermGesturesTests {
    private val compose = composeRule()

    @get:Rule
    val rules = compose.declared()

    private val went = mutableListOf<String>()
    private val scrolled = mutableListOf<Int>()
    private val sizes = mutableListOf<Int>()
    private var keyboard = false
    private var waiting = false
    private lateinit var pager: TermPager
    private lateinit var viewport: TermViewport

    private fun show(columns: Int = 20) {
        compose.setContent {
            pager = rememberTermPager(
                key = "a",
                neighbor = { step -> if (step > 0) TermStop("b", "b") else null },
                holdsInput = { waiting },
                go = { went += it.pane },
            )
            val context = compose.activity
            viewport = remember {
                TermViewport(TermFont.of(context, AppFont.MONO), TermColors(TermThemes.named(null)), 12, density = 2f)
            }
            val screen = remember { TermScreen("a", columns, listOf(listOf(TermScreen.Run("x".repeat(columns))))) }
            TermView(
                screen = screen,
                viewport = viewport,
                pager = pager,
                accent = Color.Blue,
                actions = TermViewActions(
                    scroll = { scrolled += it },
                    tap = {
                        keyboard = !keyboard
                        val undo = { keyboard = !keyboard }
                        undo
                    },
                    sizing = {},
                    sized = {
                        sizes += it
                        viewport.resize(it)
                    },
                    copy = {},
                    paste = {},
                ),
                modifier = Modifier.fillMaxSize().testTag("grid").onSizeChanged {
                    viewport.room(it.width, it.height)
                    viewport.asked(viewport.wanted)
                },
            )
        }
        compose.waitForIdle()
    }

    private fun drag(from: Offset, by: Offset, steps: Int = 20) {
        compose.onNodeWithTag("grid").performTouchInput {
            down(from)
            repeat(steps) { moveBy(by / steps.toFloat(), delayMillis = 40) }
            // Held still, so it is no fling.
            repeat(5) { moveBy(Offset.Zero, delayMillis = 60) }
            up()
        }
        compose.waitForIdle()
    }

    @Test fun aSidewaysDragPastAQuarterGoesToTheNextPane() {
        show()
        drag(Offset(500f, 600f), Offset(-250f, 20f))
        assertEquals(listOf("b"), went)
        assertTrue(scrolled.isEmpty())
    }

    @Test fun aShortDragOrOneWithNowhereToGoSpringsBack() {
        show()
        drag(Offset(500f, 600f), Offset(-120f, 0f))
        drag(Offset(200f, 600f), Offset(400f, 0f))
        assertTrue(went.isEmpty())
        assertEquals(0f, pager.offset)
    }

    @Test fun waitingInputKeepsThePaneAndTheEdgesAreLeftToTheSystem() {
        show()
        waiting = true
        drag(Offset(500f, 600f), Offset(-300f, 0f))
        waiting = false
        drag(Offset(700f, 600f), Offset(-400f, 0f))
        assertTrue(went.isEmpty())
        assertEquals(0f, pager.offset)
    }

    @Test fun inputThatStartsWaitingDuringTheSlideKeepsThePane() {
        show()
        compose.mainClock.autoAdvance = false
        compose.onNodeWithTag("grid").performTouchInput {
            down(Offset(500f, 600f))
            repeat(10) { moveBy(Offset(-30f, 0f), delayMillis = 40) }
            repeat(5) { moveBy(Offset.Zero, delayMillis = 60) }
            up()
        }
        compose.mainClock.advanceTimeByFrame()
        assertTrue(went.isEmpty())
        waiting = true
        compose.mainClock.autoAdvance = true
        compose.waitForIdle()
        assertTrue(went.isEmpty())
        assertEquals(0f, pager.offset)
        // And the terminal can still be swiped once the input went.
        waiting = false
        drag(Offset(500f, 600f), Offset(-300f, 0f))
        assertEquals(listOf("b"), went)
    }

    @Test fun aDragThatStartsUpOrDownStillScrolls() {
        show()
        drag(Offset(400f, 400f), Offset(-250f, 300f))
        assertTrue(went.isEmpty())
        assertTrue(scrolled.isNotEmpty())
    }

    @Test fun aPinchResizesAndADoubleTapGoesBackWithoutMovingTheKeyboard() {
        show()
        compose.onNodeWithTag("grid").performTouchInput {
            pinch(Offset(300f, 600f), Offset(200f, 600f), Offset(400f, 600f), Offset(500f, 600f))
        }
        compose.waitForIdle()
        assertEquals(1, sizes.size)
        assertTrue("${sizes[0]}", sizes[0] > 12)
        compose.onNodeWithTag("grid").performTouchInput { doubleClick() }
        compose.waitForIdle()
        assertEquals(12, sizes.last())
        assertEquals(false, keyboard)
        compose.onNodeWithTag("grid").performTouchInput { click() }
        assertEquals(true, keyboard)
        assertTrue(went.isEmpty())
    }

    @Test fun aScreenZoomedWiderThanTheRoomScrollsInsteadOfSwiping() {
        show(columns = 120)
        compose.onNodeWithTag("grid").performTouchInput {
            pinch(Offset(300f, 600f), Offset(100f, 600f), Offset(400f, 600f), Offset(600f, 600f))
        }
        compose.waitForIdle()
        assertTrue(sizes.isEmpty())
        assertTrue(viewport.scrollsSideways)
        drag(Offset(500f, 600f), Offset(-300f, 0f))
        assertTrue(went.isEmpty())
        assertTrue(viewport.scrollX > 0f)
    }

    @Test fun theJoystickSendsArrowsWhileDraggedAndNoneForATap() {
        val sent = mutableListOf<TermJoystick.Direction>()
        compose.setContent { Row { TermJoystickKey(onArrow = { sent += it }) } }
        val key = compose.onNodeWithContentDescription("Arrow joystick")
        key.performTouchInput { click() }
        compose.waitForIdle()
        assertTrue(sent.isEmpty())
        key.performTouchInput { down(center) }
        key.performTouchInput { moveBy(Offset(-60f, 10f)) }
        compose.waitUntil(5_000) { sent.size >= 1 }
        assertTrue(sent.all { it == TermJoystick.Direction.LEFT })
        key.performTouchInput { up() }
        compose.waitForIdle()
        val names = key.fetchSemanticsNode().config[SemanticsActions.CustomActions].map { it.label }
        assertEquals(listOf("Up", "Down", "Left", "Right"), names)
    }

    @Test fun aLockedModifierSaysSo() {
        var held by mutableStateOf(TermInput.Modifiers.NONE)
        val taps = TermModifierTaps()
        var now = 0L
        compose.setContent {
            ModifierKey("ctrl", held.ctrl, held.ctrlLocked) { held = taps.tap(TermModifierTaps.Key.CTRL, held, now) }
        }
        val key = compose.onNodeWithContentDescription("ctrl")
        key.performTouchInput { click() }
        key.assertIsSelected().assert(SemanticsMatcher.keyNotDefined(SemanticsProperties.StateDescription))
        now = 300
        key.performTouchInput { click() }
        key.assertIsSelected().assert(SemanticsMatcher.expectValue(SemanticsProperties.StateDescription, "locked"))
    }
}
