package org.sheprd.terminal

import kotlinx.serialization.KSerializer
import kotlinx.serialization.Serializable
import kotlinx.serialization.descriptors.SerialDescriptor
import kotlinx.serialization.encoding.Decoder
import kotlinx.serialization.encoding.Encoder

/**
 * A button on a terminal's key rows: the key it presses in Herdr's syntax
 * (`esc`, `ctrl+c`, `up`), or a special the app handles itself
 * ([DICTATION], [JOYSTICK], [KEYBOARD]), and what it shows (iOS `TermKey`).
 */
@Serializable
data class TermKeySpec(
    val id: String,
    val label: String,
    /** Herdr key sent to `/api/term/{pane}/keys`, or a special starting with `@`. */
    val key: String,
) {
    val isDictation: Boolean get() = key == DICTATION
    val isJoystick: Boolean get() = key == JOYSTICK
    val isKeyboard: Boolean get() = key == KEYBOARD

    /** Held down, one key repeats as a keyboard's does; Enter and specials do not, so a long press cannot answer an agent twice. */
    val repeats: Boolean get() = !key.startsWith("@") && key.substringAfterLast('+') != "enter"

    /** What a screen reader says. */
    val spoken: String get() = TermKeysLayout.choice(key)?.name ?: label

    companion object {
        const val DICTATION = "@dictation"

        /** Dragged, sends arrows ([TermJoystick]). */
        const val JOYSTICK = "@joystick"

        /** Shows and hides the keyboard. It cannot be removed from the rows: the keyboard could not come back. */
        const val KEYBOARD = "@keyboard"
    }
}

/** The keys of a terminal's two key rows, after the ctrl, alt and shift modifiers that start the top row. */
@Serializable(with = TermKeysLayout.Serializer::class)
data class TermKeysLayout(
    val top: List<TermKeySpec> = defaultTop,
    val bottom: List<TermKeySpec> = defaultBottom,
) {
    /** One key the settings offer. */
    data class Choice(val key: String, val label: String, val name: String) {
        val spec: TermKeySpec get() = TermKeySpec(id = key, label = label, key = key)
    }

    /** Which row a key is in. */
    enum class Row { TOP, BOTTOM }

    fun row(row: Row): List<TermKeySpec> = if (row == Row.TOP) top else bottom

    /** Adds [choice] to the end of [row], or takes it out when it is there; a key sits in one row at a time. */
    fun toggled(choice: Choice, row: Row): TermKeysLayout {
        val inRow = row(row).any { it.key == choice.key }
        if (inRow) {
            if (!canRemove(choice.key)) return this
            return if (row == Row.TOP) copy(top = top.filterNot { it.key == choice.key }) else copy(bottom = bottom.filterNot { it.key == choice.key })
        }
        val nextTop = top.filterNot { it.key == choice.key }
        val nextBottom = bottom.filterNot { it.key == choice.key }
        return if (row == Row.TOP) TermKeysLayout(nextTop + choice.spec, nextBottom) else TermKeysLayout(nextTop, nextBottom + choice.spec)
    }

    /** Whether taking [key] out of its row leaves the keyboard key in one. */
    fun canRemove(key: String): Boolean = key != TermKeySpec.KEYBOARD

    /**
     * The layout in today's key syntax: keys saved by earlier builds (`Escape`,
     * `Ctrl+c`, `PageUp`) renamed, or left out when the daemon cannot send
     * them; the sticky Ctrl and Alt keys go, as the modifiers now always start
     * the top row; and the keyboard key is put back if it is missing.
     */
    fun normalized(): TermKeysLayout {
        if (top.map { it.id } == legacyTopIds && bottom.map { it.id } == legacyBottomIds) return TermKeysLayout()
        fun migrate(keys: List<TermKeySpec>) = keys.mapNotNull { spec ->
            val key = legacy[spec.key] ?: spec.key
            when {
                key.isEmpty() -> null
                key.startsWith("@") || TermInput.isValid(key) -> choice(key)?.spec ?: spec.copy(key = key)
                else -> null
            }
        }.distinctBy { it.key }
        val nextTop = migrate(top)
        val nextBottom = migrate(bottom).filterNot { spec -> nextTop.any { it.key == spec.key } }
        val hasKeyboard = (nextTop + nextBottom).any { it.isKeyboard }
        val normalized = TermKeysLayout(nextTop, if (hasKeyboard) nextBottom else nextBottom + choice(TermKeySpec.KEYBOARD)!!.spec)
        return if (normalized == this) this else normalized
    }

    val isDefault: Boolean get() = top.map { it.key } == defaultTop.map { it.key } && bottom.map { it.key } == defaultBottom.map { it.key }

    companion object {
        val choices: List<Choice> = listOf(
            Choice("esc", "esc", "Escape"),
            Choice("tab", "⇥", "Tab"),
            Choice("shift+tab", "⇤", "Shift Tab"),
            Choice("enter", "⏎", "Enter"),
            // A new line without Enter: Claude Code and Codex read Ctrl-J as one.
            Choice("ctrl+j", "⇧⏎", "New line"),
            Choice("backspace", "⌫", "Delete"),
            Choice("up", "↑", "Up"),
            Choice("down", "↓", "Down"),
            Choice("left", "←", "Left"),
            Choice("right", "→", "Right"),
            Choice("|", "|", "Pipe"),
            Choice("slash", "/", "Slash"),
            Choice("minus", "-", "Minus"),
            Choice("~", "~", "Tilde"),
            Choice("backtick", "`", "Backtick"),
        ) + "acdeklruwz".map { Choice("ctrl+$it", "^${it.uppercaseChar()}", "Control ${it.uppercaseChar()}") } + listOf(
            Choice(TermKeySpec.DICTATION, "🎙\uFE0E", "Dictation"),
            Choice(TermKeySpec.JOYSTICK, "✥", "Arrow joystick"),
            Choice(TermKeySpec.KEYBOARD, "⌨\uFE0E", "Keyboard"),
        )

        fun choice(key: String): Choice? = choices.firstOrNull { it.key == key }

        private fun specs(vararg keys: String) = keys.map { choice(it)!!.spec }

        val defaultTop: List<TermKeySpec> = specs("esc", "tab", "enter", "ctrl+j", "|", "slash", "minus", "~", "backtick")

        val defaultBottom: List<TermKeySpec> = specs(
            "ctrl+c", TermKeySpec.DICTATION, "ctrl+d", "ctrl+z", "ctrl+r", "ctrl+l", "ctrl+a", "ctrl+e",
            TermKeySpec.JOYSTICK, TermKeySpec.KEYBOARD,
        )

        /** The defaults before the joystick key, which a layout saved then left out where its row was one of them. */
        private val earlierTop: List<TermKeySpec> = defaultTop + specs("up")
        private val earlierBottom: List<TermKeySpec> = specs(
            "ctrl+c", TermKeySpec.DICTATION, "ctrl+d", "ctrl+z", "ctrl+r", "ctrl+l", "ctrl+a", "ctrl+e",
            "left", "down", "right", TermKeySpec.KEYBOARD,
        )

        /** Keys earlier builds saved, in today's syntax; empty for those the daemon cannot send. */
        private val legacy: Map<String, String> = mapOf(
            "Escape" to "esc", "Tab" to "tab", "Shift+Tab" to "shift+tab", "Enter" to "enter", "Backspace" to "backspace",
            "Up" to "up", "Down" to "down", "Left" to "left", "Right" to "right",
            "/" to "slash", "-" to "minus", "Ctrl" to "", "Alt" to "",
            "Home" to "", "End" to "", "PageUp" to "", "PageDown" to "",
        ) + "acdelrwuz".associate { "Ctrl+$it" to "ctrl+$it" }

        private val legacyTopIds = listOf("esc", "tab", "ctrl", "alt", "ctrl_c", "ctrl_d", "ctrl_l", "ctrl_z")
        private val legacyBottomIds = listOf("up", "down", "left", "right", "home", "end", "pgup", "pgdn")
    }
    /**
     * Saves the default layout as nothing, so it follows the app's, and any
     * other with both its rows. Builds before the joystick key left out a row
     * that was the default of the time, so a layout with one row missing gets
     * that row back as it was.
     */
    internal object Serializer : KSerializer<TermKeysLayout> {
        @Serializable
        private class Saved(val top: List<TermKeySpec>? = null, val bottom: List<TermKeySpec>? = null)

        override val descriptor: SerialDescriptor = Saved.serializer().descriptor

        override fun serialize(encoder: Encoder, value: TermKeysLayout) = encoder.encodeSerializableValue(
            Saved.serializer(),
            if (value == TermKeysLayout()) Saved() else Saved(value.top, value.bottom),
        )

        override fun deserialize(decoder: Decoder): TermKeysLayout {
            val saved = decoder.decodeSerializableValue(Saved.serializer())
            if (saved.top == null && saved.bottom == null) return TermKeysLayout()
            return TermKeysLayout(saved.top ?: earlierTop, saved.bottom ?: earlierBottom)
        }
    }
}
