package org.sheprd.terminal

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import org.sheprd.model.TermScreen

class TermSelectionTests {
    private fun screen(vararg lines: String) = TermScreen("p", columns = 20, rows = lines.map { listOf(TermScreen.Run(it)) })

    @Test
    fun longPressSelectsTheWordUnderIt() {
        val on = TermSelection.on(screen("git status --short"))
        assertEquals(TermSelection(TermCell(0, 4), TermCell(0, 9)), on.word(TermCell(0, 6)))
        // A blank selects the cell alone.
        assertEquals(TermSelection(TermCell(0, 3), TermCell(0, 3)), on.word(TermCell(0, 3)))
    }

    @Test
    fun wideCharactersAreSelectedWhole() {
        val on = TermSelection.on(screen("ab 中文 c"))
        // 中 covers columns 3–4; a press on its second cell selects the word.
        assertEquals(TermSelection(TermCell(0, 3), TermCell(0, 6)), on.word(TermCell(0, 4)))
        assertEquals("中文", on.text(TermSelection(TermCell(0, 4), TermCell(0, 5))))
    }

    @Test
    fun dragExtendsFromTheWord() {
        val on = TermSelection.on(screen("hello world", "second line"))
        val word = on.word(TermCell(0, 6))
        val extended = on.extending(word, TermCell(1, 5))
        assertEquals("world\nsecond", on.text(extended))
        val back = on.extending(word, TermCell(0, 0))
        assertEquals("hello world", on.text(back))
        assertEquals(TermCell(0, 10), back.anchor)
    }

    @Test
    fun textTrimsTrailingBlanksAndSkipsHiddenText() {
        val screen = TermScreen(
            "p", columns = 20,
            rows = listOf(listOf(TermScreen.Run("pw "), TermScreen.Run("secret", hidden = true)), listOf(TermScreen.Run("ok   "))),
        )
        val on = TermSelection.on(screen)
        assertEquals("pw\nok", on.text(on.everything))
    }

    @Test
    fun highlightStopsAtARowsText() {
        val on = TermSelection.on(screen("abc", "abcdef"))
        val selection = TermSelection(TermCell(0, 1), TermCell(1, 2))
        assertTrue(on.highlights(selection, TermCell(0, 2)))
        assertFalse(on.highlights(selection, TermCell(0, 5)))
        assertTrue(on.highlights(selection, TermCell(1, 0)))
        assertFalse(on.highlights(selection, TermCell(1, 3)))
    }

    @Test
    fun selectionFollowsTextThatScrolledAndEndsWhenItChanged() {
        val old = screen("one", "two", "three")
        val selection = TermSelection(TermCell(1, 0), TermCell(1, 2))
        val scrolled = screen("two", "three", "four")
        assertEquals(selection.moved(-1), TermSelection.on(scrolled).following(selection, old))
        assertEquals(selection, TermSelection.on(old).following(selection, old))
        assertNull(TermSelection.on(screen("x", "y", "z")).following(selection, old))
    }

    @Test
    fun handlesSitAtTheEndsAndTakeATouchAroundThem() {
        val handles = TermHandles(TermSelection(TermCell(1, 2), TermCell(1, 5)), cellWidth = 10f, cellHeight = 20f, knob = 8f, reach = 44f)
        assertEquals(TermRect(20f, 20f, 20f, 40f), handles.bar(TermSelection.End.START))
        assertEquals(TermRect(60f, 20f, 60f, 40f), handles.bar(TermSelection.End.END))
        assertEquals(TermSelection.End.START, handles.endAt(22f, 15f))
        assertEquals(TermSelection.End.END, handles.endAt(58f, 45f))
        assertNull(handles.endAt(40f, 100f))
        val drag = TermHandleDrag.grab(handles, 61f, 30f)!!
        assertEquals(TermCell(1, 2), drag.fixed)
        val on = TermSelection.on(screen("", "abcdefghij"))
        assertEquals(TermSelection(TermCell(1, 2), TermCell(1, 8)), drag.selection(91f, 30f, handles, on))
    }
}
