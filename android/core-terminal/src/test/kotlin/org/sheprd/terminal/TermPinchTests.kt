package org.sheprd.terminal

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import org.sheprd.model.TermScreen
import org.sheprd.model.TermSize

class TermPinchTests {
    private val cell = 0.6f
    private val line = 1.2f

    private fun screen(columns: Int, rows: Int) =
        TermScreen("p", columns, List(rows) { listOf(TermScreen.Run("x".repeat(columns))) })

    @Test
    fun snapsToWholePointsWithinTheRange() {
        assertEquals(6f, TermPinch.live(12, 0.1f))
        assertEquals(24f, TermPinch.live(12, 9f))
        assertEquals(18f, TermPinch.live(12, 9f, most = 18))
        assertEquals(13, TermPinch.snapped(12.5f))
        assertEquals(12, TermPinch.valid(null))
        assertEquals(24, TermPinch.valid(99))
    }

    @Test
    fun largerTextMeansFewerColumnsAndRowsDrawnAtThatSize() {
        val small = TermGeometry.termSize(400f, 700f, cell, line, points = 6f)!!
        val large = TermGeometry.termSize(400f, 700f, cell, line, points = 24f)!!
        assertEquals(TermSize(cols = 26, rows = 23), large)
        assertTrue(small.cols > 4 * large.cols - 4 && small.rows > large.rows)
        val drawn = TermGeometry.held(large.cols, 384f, cell)
        assertTrue(drawn in 24f..25f)
        assertTrue(large.rows * drawn * line <= 684f)
    }

    @Test
    fun aSmallRoomFallsBackTowardTheDefaultButNoFurther() {
        fun at(width: Float, height: Float) = { points: Int -> TermGeometry.termSize(width, height, cell, line, points.toFloat()) }
        assertEquals(24, TermPinch.fitting(24, at(400f, 700f)))
        assertEquals(17, TermPinch.fitting(24, at(400f, 120f)))
        assertNull(TermPinch.fitting(24, at(400f, 60f)))
        assertEquals(8, TermPinch.fitting(8, at(400f, 700f)))
    }

    @Test
    fun aScreenPastTheSizeAskedForIsNotHeld() {
        val held = TermHeld()
        held.show(screen(40, 10))
        assertFalse(held.held)
        held.ask(TermSize(52, 38))
        assertTrue(held.held)
        held.show(screen(120, 10))
        assertFalse(held.held)
        held.show(screen(40, 39))
        assertFalse(held.held)
    }

    @Test
    fun theOldScreenAfterAResizeIsNotARefusalUntilItHadTime() {
        val held = TermHeld()
        held.ask(TermSize(52, 38))
        held.show(screen(52, 38))
        held.ask(TermSize(40, 30))
        assertTrue(held.held && held.settling)
        held.show(screen(52, 38))
        assertTrue(held.held)
        held.settled()
        assertFalse(held.held)
        held.show(screen(40, 30))
        assertTrue(held.held)
        // One never held is not given the benefit of the doubt.
        val refused = TermHeld()
        refused.show(screen(120, 50))
        refused.ask(TermSize(52, 38))
        assertFalse(refused.held)
    }
}
