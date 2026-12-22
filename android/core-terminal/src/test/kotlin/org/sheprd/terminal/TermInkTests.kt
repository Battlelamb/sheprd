package org.sheprd.terminal

import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class TermInkTests {
    private val light = TermThemes.named("github-light-default")

    @Test
    fun namesTakeTheThemeAndProgramsKeepTheirOwn() {
        assertEquals(light.palette[1], TermInk.color("red", light))
        assertEquals(light.palette[15], TermInk.color("bright_white", light))
        assertEquals(0x12AB9F, TermInk.color("#12ab9f", light))
        for (odd in listOf(null, "", "mauve", "#12", "#-12345", "#12ab9g", "bright_")) assertNull(odd, TermInk.color(odd, light))
    }

    @Test
    fun anUnknownThemeIsTheDefault() {
        assertEquals(TermThemes.all.first(), TermThemes.named("gone"))
        assertEquals(TermThemes.all.first(), TermThemes.named(null))
    }

    @Test
    fun marksStandOutOnEveryTheme() {
        assertEquals(21.0, TermInk.contrast(0xFFFFFF, 0), 0.01)
        for (theme in TermThemes.all) {
            val mark = TermInk.standingOut(listOf(0x8AB4F8, 0x1A56DB), theme.background, theme.foreground)
            assertTrue(theme.id, TermInk.contrast(mark, theme.background) >= 3)
        }
    }
}
