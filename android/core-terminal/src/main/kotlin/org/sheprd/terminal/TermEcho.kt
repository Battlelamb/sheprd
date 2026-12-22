package org.sheprd.terminal

/**
 * What was just typed into a terminal, shown above the keys so typing is
 * never blind (iOS `TermEcho`). Each input keeps one entry, in the order
 * sent. The line stays whole while typing goes on, and clears once the
 * computer took everything and typing paused for [QUIET_MS]. Times are
 * monotonic milliseconds.
 */
class TermEcho {
    private sealed class State {
        data object Queued : State()
        data object Sent : State()
        data class Taken(val at: Long) : State()
    }

    /** [glyph] is the key's character, `⏎` or `⇥`, null for backspace, and empty for what shows nothing. */
    private class Entry(val glyph: String?, var state: State)

    private val entries = mutableListOf<Entry>()
    private var typedAt: Long? = null

    /** What the strip shows: typed characters, with backspaces taking back the ones before them. */
    val text: String
        get() {
            val shown = mutableListOf<String>()
            for (entry in entries) {
                val glyph = entry.glyph
                if (glyph == null) {
                    if (shown.isNotEmpty()) shown.removeAt(shown.lastIndex)
                    continue
                }
                shown += TermInput.graphemes(glyph)
            }
            return shown.joinToString("")
        }

    /** Whether the computer has taken every input on the line. */
    val allTaken: Boolean get() = entries.all { it.state is State.Taken }

    fun queue(send: TermInput.Send, now: Long) {
        typedAt = now
        when (send) {
            is TermInput.Send.Keys -> send.keys.forEach { entries += Entry(glyph(it), State.Queued) }
            is TermInput.Send.Paste -> entries += Entry("", State.Queued)
        }
    }

    /** The next [count] queued inputs left in one request. */
    fun sending(count: Int) {
        var left = count
        for (entry in entries) {
            if (left == 0) break
            if (entry.state == State.Queued) {
                entry.state = State.Sent
                left -= 1
            }
        }
    }

    /** The computer took the request out. */
    fun delivered(now: Long) {
        for (entry in entries) if (entry.state == State.Sent) entry.state = State.Taken(now)
    }

    /** The request out never left the phone: its inputs wait again. */
    fun unsent() {
        for (entry in entries) if (entry.state == State.Sent) entry.state = State.Queued
    }

    /** The request out may or may not have arrived: only what still waits stays on the line. */
    fun lost() {
        entries.removeAll { it.state != State.Queued }
    }

    /** Clears the line when the computer took all of it and nothing was typed for [QUIET_MS] before [now]. */
    fun settle(now: Long) {
        val typed = typedAt ?: return
        if (allTaken && now - typed >= QUIET_MS) entries.clear()
    }

    /** Cancels the last entry when it is still queued; returns whether one was removed. */
    fun cancelLastQueued(now: Long): Boolean {
        val last = entries.lastOrNull() ?: return false
        if (last.state != State.Queued) return false
        entries.removeAt(entries.lastIndex)
        typedAt = now
        return true
    }

    /** A request failed: what followed it is dropped too. */
    fun clear() = entries.clear()

    companion object {
        /** How long typing must pause before a fully taken line clears. */
        const val QUIET_MS = 2_000L

        /** Whether a queued [key] is a single printable character a following plain backspace can cancel. */
        fun isCancellableKey(key: String): Boolean =
            key.codePointCount(0, key.length) == 1 || key in setOf("space", "plus", "minus", "slash", "backtick")

        /** What a key in Herdr's syntax shows. */
        fun glyph(key: String): String? {
            if (key.codePointCount(0, key.length) == 1) return key
            return when (key) {
                "space" -> " "
                "plus" -> "+"
                "minus" -> "-"
                "slash" -> "/"
                "backtick" -> "`"
                "enter" -> "⏎"
                "tab" -> "⇥"
                "backspace" -> null
                else -> ""
            }
        }
    }
}
