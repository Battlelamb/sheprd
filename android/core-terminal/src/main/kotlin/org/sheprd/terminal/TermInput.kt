package org.sheprd.terminal

import java.text.BreakIterator

/**
 * What typing into a terminal sends, in the key syntax of Herdr's
 * `pane.send_keys` (`POST /api/term/{pane}/keys`): modifiers joined by `+`,
 * then a named key, `f1` to `f12`, or one printable character. Mirrors iOS
 * `TermInput`; the daemon refuses anything else (`valid_key` in
 * `sheprd-remote-control`).
 */
object TermInput {
    /** The most keys one request carries, as the daemon allows. */
    const val MAX_KEYS = 64

    /** The most UTF-8 bytes one paste request carries, as the daemon allows. */
    const val MAX_PASTE = 64 * 1024

    /** The most text one paste from the phone sends, over as many requests. */
    const val MAX_PASTED = 1024 * 1024

    /** Named keys the daemon reads besides single characters and `f1`–`f12`. */
    val NAMED = setOf(
        "backspace", "backtick", "down", "enter", "esc", "left", "minus", "plus", "right", "slash", "space", "tab", "up",
    )

    /** Held modifiers for the next key; a locked one stays held for every key until it is tapped again. */
    data class Modifiers(
        val ctrl: Boolean = false,
        val alt: Boolean = false,
        val shift: Boolean = false,
        val ctrlLocked: Boolean = false,
        val altLocked: Boolean = false,
    ) {
        val isEmpty: Boolean get() = !ctrl && !alt && !shift

        /** What stays held after a key: ctrl and alt only while locked, shift latches for runs of shift+arrows. */
        val afterKey: Modifiers get() = copy(ctrl = ctrlLocked, alt = altLocked)

        fun withoutShift(): Modifiers = copy(shift = false)

        companion object {
            val NONE = Modifiers()
        }
    }

    /** The keys a held shift changes; others ignore it, so ^C stays an interrupt while shift is latched. */
    private val shiftable = setOf("down", "left", "right", "tab", "up")

    /** One request's worth of input. */
    sealed class Send {
        data class Keys(val keys: List<String>) : Send()

        /** Text sent whole; Herdr wraps it in a bracketed paste when the program asked for one. */
        data class Paste(val text: String) : Send()
    }

    /**
     * Typed text as keys; [modifiers] apply to the first character only, as
     * a sticky ctrl on the key row does, unless they are locked. Text longer than one request goes as
     * pastes, split as [pastes] does, unless a modifier is held. A character the daemon cannot take
     * as one key (an emoji with a variation selector, a flag) goes as its own
     * paste in place, so nothing typed is dropped.
     */
    fun sends(text: String, modifiers: Modifiers = Modifiers.NONE): List<Send> {
        val characters = graphemes(text)
        val hasNewline = characters.any { it == "\n" || it == "\r" || it == "\r\n" }
        // A space with no key name (Japanese input's full-width U+3000) would
        // be refused as a key; a typed line stays keys so Enter is pressed.
        if (modifiers.isEmpty && !hasNewline && characters.any { isWhitespace(it) && key(it) == null }) {
            return pastes(text)
        }
        if (modifiers.isEmpty && !hasNewline && characters.size > MAX_KEYS) return pastes(text)
        val sends = mutableListOf<Send>()
        var keys = mutableListOf<String>()
        fun flush() {
            if (keys.isNotEmpty()) sends += Send.Keys(keys)
            keys = mutableListOf()
        }
        characters.forEachIndexed { index, character ->
            val key = key(character, if (index == 0) modifiers else modifiers.afterKey.withoutShift())
            when {
                key != null -> {
                    keys += key
                    if (keys.size == MAX_KEYS) flush()
                }
                isPrintable(character) -> {
                    flush()
                    sends += Send.Paste(character)
                }
            }
        }
        flush()
        return sends
    }

    /**
     * Text as pastes of at most [limit] UTF-8 bytes, in order, each ending
     * after a line where one fits and never inside a character.
     */
    fun pastes(text: String, limit: Int = MAX_PASTE): List<Send> {
        val sends = mutableListOf<Send>()
        var rest = text
        while (rest.isNotEmpty()) {
            if (utf8(rest) <= limit) {
                sends += Send.Paste(rest)
                break
            }
            var end = 0
            var line = -1
            var bytes = 0
            var index = 0
            while (index < rest.length) {
                val codePoint = rest.codePointAt(index)
                val next = index + Character.charCount(codePoint)
                bytes += utf8(codePoint)
                if (bytes > limit) break
                end = next
                if (codePoint == '\n'.code) line = next
                index = next
            }
            // A code point is at most four bytes; a smaller limit sends one.
            val cut = if (line > 0) line else if (end > 0) end else Character.charCount(rest.codePointAt(0))
            sends += Send.Paste(rest.substring(0, cut))
            rest = rest.substring(cut)
        }
        return sends
    }

    /** One character (a grapheme) as a key, or null for what the daemon would refuse. */
    fun key(character: String, modifiers: Modifiers = Modifiers.NONE): String? {
        val name = when (character) {
            " " -> "space"
            "\n", "\r", "\r\n" -> "enter"
            "\t" -> "tab"
            "+" -> "plus"
            "-" -> "minus"
            "/" -> "slash"
            "`" -> "backtick"
            else -> {
                // The daemon takes one Unicode scalar that is not a control or whitespace.
                if (character.isEmpty() || character.codePointCount(0, character.length) != 1) return null
                val codePoint = character.codePointAt(0)
                if (Character.isISOControl(codePoint) || Character.isWhitespace(codePoint) || isIgnorable(codePoint)) return null
                // A held ctrl names the letter, as terminals read `ctrl+c`.
                if (modifiers.ctrl) character.lowercase() else character
            }
        }
        return named(name, modifiers)
    }

    /** A named key (`esc`, `up`) or a combination (`ctrl+c`) from the key row, with the [held] modifiers added. */
    fun pressed(name: String, held: Modifiers = Modifiers.NONE): String {
        val parts = name.split('+')
        val key = parts.last()
        var modifiers = if (key in shiftable) held else held.withoutShift()
        for (part in parts.dropLast(1)) {
            modifiers = when (part) {
                "ctrl" -> modifiers.copy(ctrl = true)
                "alt" -> modifiers.copy(alt = true)
                "shift" -> modifiers.copy(shift = true)
                else -> modifiers
            }
        }
        return named(key, modifiers)
    }

    /** [name] with [modifiers], in the order the daemon checks them. */
    fun named(name: String, modifiers: Modifiers = Modifiers.NONE): String = buildString {
        if (modifiers.ctrl) append("ctrl+")
        if (modifiers.alt) append("alt+")
        if (modifiers.shift) append("shift+")
        append(name)
    }

    /** Whether [key] is one the daemon takes: what `valid_key` checks. */
    fun isValid(key: String): Boolean {
        if (key.isEmpty() || key.toByteArray().size > 32) return false
        val parts = key.split('+')
        val last = parts.last()
        if (!parts.dropLast(1).all { it == "ctrl" || it == "alt" || it == "shift" }) return false
        val single = last.codePointCount(0, last.length) == 1 && last.codePointAt(0).let {
            !Character.isISOControl(it) && !Character.isWhitespace(it)
        }
        val function = last.startsWith("f") && last.drop(1).toIntOrNull()?.let { it in 1..12 } == true
        return single || function || last in NAMED
    }

    /**
     * The key a hardware press sends: [named] for keys with a name (`up`,
     * `esc`, `tab`, `f5`), or [character] with ctrl or alt held. Plain
     * typing arrives as text instead (null), and meta (⌘, Search)
     * shortcuts stay with the system.
     */
    fun hardware(named: String?, character: String?, modifiers: Modifiers, meta: Boolean): String? {
        if (meta) return null
        if (named != null) return named(named, modifiers)
        if (!modifiers.ctrl && !modifiers.alt) return null
        return character?.let { key(it, modifiers.withoutShift()) }
    }

    /** [text] split into user-perceived characters. */
    fun graphemes(text: String): List<String> {
        if (text.isEmpty()) return emptyList()
        val iterator = BreakIterator.getCharacterInstance()
        iterator.setText(text)
        val out = ArrayList<String>(text.length)
        var start = iterator.first()
        var end = iterator.next()
        while (end != BreakIterator.DONE) {
            out += text.substring(start, end)
            start = end
            end = iterator.next()
        }
        return out
    }

    private fun isWhitespace(character: String) = character.isNotEmpty() && character.all { it.isWhitespace() }

    private fun isPrintable(character: String) =
        character.isNotEmpty() && !character.codePoints().allMatch { Character.isISOControl(it) || isIgnorable(it) }

    private fun isIgnorable(codePoint: Int) =
        codePoint in 0x200B..0x200F || codePoint in 0x2060..0x206F || codePoint in 0xFE00..0xFE0F || codePoint == 0xFEFF

    private fun utf8(text: String) = text.toByteArray(Charsets.UTF_8).size

    private fun utf8(codePoint: Int) = when {
        codePoint < 0x80 -> 1
        codePoint < 0x800 -> 2
        codePoint < 0x10000 -> 3
        else -> 4
    }
}
