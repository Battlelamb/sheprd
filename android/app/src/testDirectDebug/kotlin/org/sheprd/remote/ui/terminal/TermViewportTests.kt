package org.sheprd.remote.ui.terminal

import android.app.Application
import org.junit.Assert.assertEquals
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import org.sheprd.model.TermScreen
import org.sheprd.terminal.TermCell
import org.sheprd.terminal.TermSelection

@RunWith(RobolectricTestRunner::class)
@Config(application = Application::class, sdk = [35])
class TermViewportTests {
    private fun screen(vararg lines: String) = TermScreen("p", columns = 20, rows = lines.map { listOf(TermScreen.Run(it)) })

    @Test
    fun copyingAfterOutputScrolledTakesTheTextStillHighlighted() {
        val viewport = TermViewport(TermFont(), density = 1f)
        viewport.show(screen("one", "two", "three"))
        viewport.selection = TermSelection(TermCell(1, 0), TermCell(1, 2))

        viewport.show(screen("two", "three", "four"))

        assertEquals(TermSelection(TermCell(0, 0), TermCell(0, 2)), viewport.selection)
        assertEquals("two", viewport.selectedText())
    }
}
