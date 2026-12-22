package org.sheprd.terminal

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import org.sheprd.terminal.TermInput.Modifiers
import org.sheprd.terminal.TermInput.Send

class TermInputTests {
    @Test
    fun typedTextUsesTheDaemonsKeyNames() {
        assertEquals(listOf(Send.Keys(listOf("l", "s", "space", "minus", "l", "enter"))), TermInput.sends("ls -l\n"))
        assertEquals(listOf(Send.Keys(listOf("plus", "slash", "backtick", "tab"))), TermInput.sends("+/`\t"))
    }

    @Test
    fun heldModifiersApplyToTheFirstCharacterOnly() {
        assertEquals(listOf(Send.Keys(listOf("ctrl+c", "d"))), TermInput.sends("Cd", Modifiers(ctrl = true)))
        assertEquals(listOf(Send.Keys(listOf("ctrl+alt+space"))), TermInput.sends(" ", Modifiers(ctrl = true, alt = true)))
    }

    @Test
    fun longTextAndFullWidthSpacesArePasted() {
        val long = "x".repeat(TermInput.MAX_KEYS + 1)
        assertEquals(listOf(Send.Paste(long)), TermInput.sends(long))
        assertEquals(listOf(Send.Paste("日本\u3000語")), TermInput.sends("日本\u3000語"))
        // A keyboard's clipboard insertion past one request goes in requests the daemon takes.
        val huge = "x".repeat(TermInput.MAX_PASTE + 10)
        assertEquals(TermInput.pastes(huge), TermInput.sends(huge))
        assertEquals(2, TermInput.sends(huge).size)
        // A typed line with a newline stays keys, in requests of at most 64.
        val sends = TermInput.sends("$long\n")
        assertEquals(listOf(64, 2), sends.map { (it as Send.Keys).keys.size })
    }

    @Test
    fun charactersTheDaemonCannotTakeAsKeysArePastedInPlace() {
        assertEquals(
            listOf(Send.Keys(listOf("a")), Send.Paste("❤️"), Send.Keys(listOf("b"))),
            TermInput.sends("a❤️b"),
        )
        assertEquals(listOf(Send.Keys(listOf("👍", "中"))), TermInput.sends("👍中"))
    }

    @Test
    fun everySentKeyIsOneTheDaemonAccepts() {
        val keys = TermInput.sends("Hello, wörld! 中文 👍 ~|\\\"'\n").flatMap { (it as? Send.Keys)?.keys.orEmpty() }
        assertTrue(keys.isNotEmpty())
        keys.forEach { assertTrue("$it", TermInput.isValid(it)) }
        assertFalse(TermInput.isValid("Escape"))
        assertFalse(TermInput.isValid("Ctrl+c"))
        assertTrue(TermInput.isValid("ctrl+alt+shift+f12"))
    }

    @Test
    fun pressedKeysAddHeldModifiersAndShiftOnlyWhereItMatters() {
        assertEquals("ctrl+up", TermInput.pressed("up", Modifiers(ctrl = true)))
        assertEquals("shift+left", TermInput.pressed("left", Modifiers(shift = true)))
        assertEquals("ctrl+c", TermInput.pressed("ctrl+c", Modifiers(shift = true)))
        assertEquals("ctrl+alt+c", TermInput.pressed("ctrl+c", Modifiers(alt = true)))
        assertEquals(Modifiers(shift = true), Modifiers(ctrl = true, shift = true).afterKey)
    }

    @Test
    fun pastesSplitAtLinesWithinTheLimit() {
        val sends = TermInput.pastes("aaaa\nbbbb\ncc", limit = 6)
        assertEquals(listOf(Send.Paste("aaaa\n"), Send.Paste("bbbb\n"), Send.Paste("cc")), sends)
        // Never inside a character: é is two bytes.
        assertEquals(listOf(Send.Paste("éé"), Send.Paste("é")), TermInput.pastes("ééé", limit = 5))
        assertEquals(listOf(Send.Paste("short")), TermInput.pastes("short"))
    }

    @Test
    fun hardwareKeysMapNamedKeysAndChordsButLeaveTypingAndMetaAlone() {
        assertEquals("shift+tab", TermInput.hardware("tab", null, Modifiers(shift = true), meta = false))
        assertEquals("ctrl+c", TermInput.hardware(null, "c", Modifiers(ctrl = true, shift = true), meta = false))
        assertEquals("alt+b", TermInput.hardware(null, "b", Modifiers(alt = true), meta = false))
        assertEquals("f5", TermInput.hardware("f5", null, Modifiers.NONE, meta = false))
        assertNull(TermInput.hardware(null, "a", Modifiers.NONE, meta = false))
        assertNull(TermInput.hardware(null, "v", Modifiers(ctrl = true), meta = true))
    }
}
