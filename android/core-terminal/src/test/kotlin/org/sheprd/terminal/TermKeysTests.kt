package org.sheprd.terminal

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class TermKeysTests {
    @Test
    fun everyOfferedKeyIsOneTheDaemonAccepts() {
        TermKeysLayout.choices.filterNot { it.key.startsWith("@") }.forEach { assertTrue(it.key, TermInput.isValid(it.key)) }
    }

    @Test
    fun defaultsMatchIosAndKeepTheKeyboardKey() {
        assertEquals(listOf("esc", "tab", "enter", "ctrl+j", "|", "slash", "minus", "~", "backtick", "up"), TermKeysLayout.defaultTop.map { it.key })
        assertTrue(TermKeysLayout().bottom.any { it.isKeyboard })
        assertTrue(TermKeysLayout().isDefault)
    }

    @Test
    fun savedLegacyLayoutsMigrateToTodaysSyntax() {
        val legacyDefault = TermKeysLayout(
            top = listOf("esc", "tab", "ctrl", "alt", "ctrl_c", "ctrl_d", "ctrl_l", "ctrl_z").map { TermKeySpec(it, it, "x") },
            bottom = listOf("up", "down", "left", "right", "home", "end", "pgup", "pgdn").map { TermKeySpec(it, it, "x") },
        )
        assertEquals(TermKeysLayout(), legacyDefault.normalized())

        val custom = TermKeysLayout(
            top = listOf(TermKeySpec("esc", "Esc", "Escape"), TermKeySpec("ctrl", "Ctrl", "Ctrl"), TermKeySpec("ctrl_r", "^R", "Ctrl+r")),
            bottom = listOf(TermKeySpec("home", "Home", "Home"), TermKeySpec("slash", "/", "/"), TermKeySpec("up", "↑", "Up")),
        ).normalized()
        assertEquals(listOf("esc", "ctrl+r"), custom.top.map { it.key })
        assertEquals(listOf("slash", "up", TermKeySpec.KEYBOARD), custom.bottom.map { it.key })
        assertEquals(custom, custom.normalized())
    }

    @Test
    fun toggledMovesAKeyBetweenRowsButNeverDropsTheKeyboard() {
        val layout = TermKeysLayout()
        val esc = TermKeysLayout.choice("esc")!!
        val moved = layout.toggled(esc, TermKeysLayout.Row.BOTTOM)
        assertFalse(moved.top.any { it.key == "esc" })
        assertEquals("esc", moved.bottom.last().key)
        assertFalse(moved.toggled(esc, TermKeysLayout.Row.BOTTOM).bottom.any { it.key == "esc" })
        val keyboard = TermKeysLayout.choice(TermKeySpec.KEYBOARD)!!
        assertEquals(layout, layout.toggled(keyboard, TermKeysLayout.Row.BOTTOM))
        assertTrue(layout.toggled(keyboard, TermKeysLayout.Row.TOP).top.any { it.isKeyboard })
    }

    @Test
    fun enterAndSpecialsDoNotRepeat() {
        assertFalse(TermKeysLayout.choice("enter")!!.spec.repeats)
        assertFalse(TermKeysLayout.choice(TermKeySpec.DICTATION)!!.spec.repeats)
        assertTrue(TermKeysLayout.choice("up")!!.spec.repeats)
    }
}
