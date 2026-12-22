package org.sheprd.terminal

import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Test
import org.sheprd.model.TermScreen
import org.sheprd.model.TermSize

class TermGeometryTests {
    // Roughly a monospaced font's: 0.6 em wide, 1.2 em tall.
    private val cell = 0.6f
    private val line = 1.2f

    @Test
    fun aPhoneScreenFitsAboutFiftyColumns() {
        val size = TermGeometry.termSize(width = 400f, height = 700f, cellRatio = cell, lineRatio = line)!!
        assertEquals((384f / (cell * 12f)).toInt(), size.cols)
        val drawn = TermGeometry.fit(size.cols, 384f, cell)
        assertEquals(((700f - 16f) / (drawn * line)).toInt(), size.rows)
    }

    @Test
    fun tooSmallRoomAsksForNoSizeAndHugeRoomIsCapped() {
        assertNull(TermGeometry.termSize(width = 150f, height = 700f, cellRatio = cell, lineRatio = line))
        assertNull(TermGeometry.termSize(width = 400f, height = 60f, cellRatio = cell, lineRatio = line))
        assertEquals(TermSize(400, 200), TermGeometry.termSize(width = 5000f, height = 5000f, cellRatio = cell, lineRatio = line))
    }

    @Test
    fun fitKeepsTheFontReadable() {
        assertEquals(14f, TermGeometry.fit(10, 400f, cell))
        assertEquals(4f, TermGeometry.fit(1000, 400f, cell))
    }

    @Test
    fun wideCharactersCoverTwoCells() {
        assertEquals(2, TermCells.cells("中"))
        assertEquals(2, TermCells.cells("👍"))
        assertEquals(2, TermCells.cells("❤️"))
        assertEquals(1, TermCells.cells("é"))
        assertEquals(5, TermCells.cells("ab中c"))
        val laid = TermCells.laidOut(listOf(TermScreen.Run("a中b")))
        assertEquals(listOf(0, 1, 3), laid.map { it.column })
    }

    @Test
    fun fitColumnsCountsCellsAndHoldsThePhonesSize() {
        val screen = TermScreen("p", columns = 3, rows = listOf(listOf(TermScreen.Run("中中中"))))
        assertEquals(6, TermCells.fitColumns(screen, held = null))
        assertEquals(50, TermCells.fitColumns(screen, held = TermSize(50, 20)))
    }

    @Test
    fun paperIsTheFillMostRowsEndIn() {
        val screen = TermScreen(
            "p", columns = 10,
            rows = listOf(
                listOf(TermScreen.Run("a", bg = "#ffffff")),
                listOf(TermScreen.Run("b", bg = "#ffffff")),
                listOf(TermScreen.Run("c", bg = "blue")),
                listOf(TermScreen.Run("d", bg = "red", inverse = true)),
            ),
        )
        assertEquals("#ffffff", TermCells.paper(screen))
        assertNull(TermCells.fill(screen.rows[3]))
    }

    @Test
    fun blockElementsAreShapes() {
        assertEquals(TermBlock(), TermBlock.of("█"))
        assertEquals(TermBlock(y = 0.5f, height = 0.5f), TermBlock.of("▄"))
        assertNull(TermBlock.of("a"))
    }

    @Test
    fun swipesSendANotchPerLineAndFlingsCoastWithinTheLimit() {
        assertEquals(2, TermScroll.notches(translation = 50f, line = 20f, sent = 0))
        assertEquals(0, TermScroll.notches(translation = 50f, line = 20f, sent = 2))
        assertEquals(-1, TermScroll.notches(translation = -25f, line = 20f, sent = 0))
        assertEquals(TermScroll.COAST_LIMIT, TermScroll.coast(velocity = 100_000f, line = 20f))
        assertEquals(3, TermScroll.coast(velocity = 200f, line = 20f))
    }

    @Test
    fun waitingSaysWhyAfterPatience() {
        assertEquals(TermWait.Loading, TermWait.of(null, TermWait.Link.Connecting, waitedMs = 1_000))
        assertEquals(TermWait.Slow, TermWait.of(null, TermWait.Link.Online, waitedMs = TermWait.PATIENCE_MS))
        assertEquals(TermWait.Refused("no"), TermWait.of("no", TermWait.Link.Offline("down"), waitedMs = 0))
        assertEquals(TermWait.Unreachable("down"), TermWait.of(null, TermWait.Link.Offline("down"), waitedMs = 0))
        assertEquals("The computer is not paired.", TermWait.of(null, null, waitedMs = 0).message)
    }
}
