package org.sheprd.terminal

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import org.sheprd.model.Home.TerminalRow

class TermSwipeTests {
    private fun tab(id: String, vararg panes: String) =
        TerminalRow(tab = id, label = "Tab $id", panes = panes.map { TerminalRow.Pane(pane = it, label = if (it == "b") "logs" else null) })

    private val terminals = listOf(tab("1", "a", "b"), tab("empty"), tab("2", "c"), tab("3", "d", "e"))

    @Test
    fun walksPanesThenTabsWithoutWrapping() {
        fun walk(from: String, step: Int) = generateSequence(from) { TermStops.next(terminals, it, step)?.pane }.toList()
        assertEquals(listOf("a", "b", "c", "d", "e"), walk("a", 1))
        assertEquals(listOf("e", "d", "c", "b", "a"), walk("e", -1))
        assertNull(TermStops.next(terminals, "gone", 1))
        assertEquals(TermStop("b", "logs"), TermStops.next(terminals, "a", 1))
        assertEquals(TermStop("c", "Tab 2"), TermStops.next(terminals, "b", 1))
    }

    @Test
    fun onlyASidewaysStartIsASwipe() {
        assertTrue(TermSwipe.isSideways(-20f, 10f))
        assertFalse(TermSwipe.isSideways(-20f, 11f))
        assertFalse(TermSwipe.isSideways(0f, 0f))
    }

    @Test
    fun theBackGesturesKeepTheirEdges() {
        assertFalse(TermSwipe.isClearOfEdges(23f, 400f, 0f, 0f))
        assertTrue(TermSwipe.isClearOfEdges(24f, 400f, 0f, 0f))
        assertFalse(TermSwipe.isClearOfEdges(30f, 400f, left = 40f, right = 40f))
        assertFalse(TermSwipe.isClearOfEdges(365f, 400f, left = 40f, right = 40f))
        assertFalse(TermSwipe.isClearOfEdges(377f, 400f, 0f, 0f))
    }

    @Test
    fun goesPastAQuarterOrOnAFling() {
        assertFalse(TermSwipe.commits(-100f, 0f, 400f))
        assertTrue(TermSwipe.commits(-101f, 0f, 400f))
        assertTrue(TermSwipe.commits(-20f, -400f, 400f))
        assertTrue(TermSwipe.commits(20f, 400f, 400f))
        // Flung back the way it came.
        assertFalse(TermSwipe.commits(-200f, 500f, 400f))
        assertFalse(TermSwipe.commits(0f, 900f, 400f))
        assertEquals(1, TermSwipe.step(-5f))
        assertEquals(-1, TermSwipe.step(5f))
    }
}
