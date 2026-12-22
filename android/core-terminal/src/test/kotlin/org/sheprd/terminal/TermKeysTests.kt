package org.sheprd.terminal

import kotlinx.serialization.json.Json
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
        assertEquals(listOf("esc", "tab", "enter", "ctrl+j", "|", "slash", "minus", "~", "backtick"), TermKeysLayout.defaultTop.map { it.key })
        assertEquals(listOf("ctrl+e", TermKeySpec.JOYSTICK, TermKeySpec.KEYBOARD), TermKeysLayout.defaultBottom.map { it.key }.takeLast(3))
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

    @Test
    fun arrowsStayOnOfferAndTheJoystickNeverRepeats() {
        for (key in listOf("up", "down", "left", "right", TermKeySpec.JOYSTICK)) assertTrue(key, TermKeysLayout.choice(key) != null)
        assertFalse(TermKeysLayout.choice(TermKeySpec.JOYSTICK)!!.spec.repeats)
    }

    @Test
    fun layoutsSavedBeforeTheJoystickKeepTheirKeys() {
        val json = Json { ignoreUnknownKeys = true }
        val esc = """[{"id":"esc","label":"esc","key":"esc"}]"""
        // Earlier builds left out a row that was the default.
        val top = json.decodeFromString<TermKeysLayout>("""{"top":$esc}""").normalized()
        assertEquals(listOf("esc"), top.top.map { it.key })
        assertEquals(listOf("left", "down", "right", TermKeySpec.KEYBOARD), top.bottom.map { it.key }.takeLast(4))
        assertFalse(top.bottom.any { it.isJoystick })
        val bottom = json.decodeFromString<TermKeysLayout>("""{"bottom":$esc}""")
        assertEquals("up", bottom.top.last().key)
        // Someone who never changed them follows the new defaults.
        assertEquals(TermKeysLayout(), json.decodeFromString<TermKeysLayout>("{}").normalized())
    }

    @Test
    fun savingKeepsBothRowsUnlessBothAreTheDefaults() {
        val json = Json { ignoreUnknownKeys = true }
        val custom = TermKeysLayout().toggled(TermKeysLayout.choice("esc")!!, TermKeysLayout.Row.TOP)
        val saved = json.encodeToString(TermKeysLayout.serializer(), custom)
        assertTrue(saved, "\"bottom\"" in saved)
        assertEquals(custom, json.decodeFromString<TermKeysLayout>(saved))
        assertEquals("{}", json.encodeToString(TermKeysLayout.serializer(), TermKeysLayout()))
    }
}
