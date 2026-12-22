package org.sheprd.remote.ui.terminal

import android.app.Application
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.graphics.Color
import androidx.test.core.app.ApplicationProvider
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode
import org.sheprd.model.AppFont
import org.sheprd.model.TermScreen
import org.sheprd.terminal.TermCell
import org.sheprd.terminal.TermSelection
import org.sheprd.terminal.TermThemes

@RunWith(RobolectricTestRunner::class)
@GraphicsMode(GraphicsMode.Mode.NATIVE)
@Config(application = Application::class, sdk = [35])
class TermViewportTests {
    private fun screen(vararg lines: String) = TermScreen("p", columns = 20, rows = lines.map { listOf(TermScreen.Run(it)) })

    private val context get() = ApplicationProvider.getApplicationContext<Application>()

    private fun viewport(points: Int = 12) =
        TermViewport(TermFont.of(context, AppFont.MONO), TermColors(TermThemes.named(null)), points, density = 1f).apply { room(400, 700) }

    @Test
    fun copyingAfterOutputScrolledTakesTheTextStillHighlighted() {
        val viewport = viewport()
        viewport.show(screen("one", "two", "three"))
        viewport.selection = TermSelection(TermCell(1, 0), TermCell(1, 2))

        viewport.show(screen("two", "three", "four"))

        assertEquals(TermSelection(TermCell(0, 0), TermCell(0, 2)), viewport.selection)
        assertEquals("two", viewport.selectedText())
    }

    @Test
    fun everyBundledFontKeepsLettersInTheirCells() {
        for (font in AppFont.entries.filter { it.isMonospace }) {
            val face = TermFont.of(context, font)
            for (run in listOf(TermScreen.Run(""), TermScreen.Run("", bold = true), TermScreen.Run("", italic = true))) {
                face.style(run, size = 34f, ink = Color.White)
                // Pairs a coding font would join, and wide and narrow letters.
                for (text in listOf("MMMMMMMMMM", "iiiiiiiiii", "-> != === ", "fi ffi www")) {
                    assertEquals("$font $run $text", text.length * face.cellRatio * 34f, widths(face, text), 0.2f)
                }
            }
        }
    }

    private fun widths(face: TermFont, text: String): Float =
        FloatArray(text.length).also { face.paint.getTextWidths(text, it) }.sum()

    @Test
    fun aHeldTerminalIsDrawnAtThePersonsSizeAndPinchedToAWholePoint() {
        val viewport = viewport(points = 16)
        viewport.show(screen("one"))
        assertTrue(viewport.phoneSized)
        assertEquals(16f, viewport.size, 1f)
        viewport.sizeBy(1.2f, Offset(100f, 100f), Offset(100f, 100f))
        assertEquals(19, viewport.pinchedPoints)
        viewport.resize(viewport.pinchedPoints)
        assertEquals(19f, viewport.size, 1f)
        assertEquals(viewport.sizeAt(19), viewport.wanted)
        repeat(9) { viewport.sizeBy(2f, Offset.Zero, Offset.Zero) }
        assertEquals(24, viewport.pinchedPoints)
    }

    @Test
    fun aTerminalWiderThanThePhoneOnlyZooms() {
        val viewport = viewport()
        viewport.show(TermScreen("p", columns = 120, rows = listOf(listOf(TermScreen.Run("x".repeat(120))))))
        viewport.asked(viewport.wanted)
        assertFalse(viewport.phoneSized)
        assertFalse(viewport.scrollsSideways)
        viewport.zoomBy(2f)
        viewport.endZoom()
        assertTrue(viewport.scrollsSideways)
        assertEquals(12, viewport.points)
    }
}
