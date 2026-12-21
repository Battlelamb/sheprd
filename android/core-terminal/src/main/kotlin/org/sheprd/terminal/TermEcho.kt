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

/**
 * Pending outgoing terminal requests paired with [TermEcho] (iOS
 * `TermSendQueue`): batches adjacent keys up to [TermInput.MAX_KEYS], and
 * cancels an unsent printable character locally when a plain backspace
 * arrives before it is sent. One request is in flight at a time; the
 * caller pops the next batch only after the last one answered.
 */
class TermSendQueue {
    data class Batch(val send: TermInput.Send, val tag: Int? = null)

    private val pending = ArrayDeque<Batch>()
    val echo = TermEcho()

    val isEmpty: Boolean get() = pending.isEmpty()

    /** Snapshot of what is queued, for tests. */
    val queued: List<Batch> get() = pending.toList()

    /**
     * Queues [sends] at [now]. A plain `backspace` cancels the trailing queued
     * printable character instead of sending both; [tag] marks the last send,
     * whose delivery a caller waits on.
     */
    fun enqueue(sends: List<TermInput.Send>, now: Long, tag: Int? = null) {
        sends.forEachIndexed { index, send ->
            val batchTag = if (index == sends.lastIndex) tag else null
            when {
                send is TermInput.Send.Keys && batchTag == null -> for (key in send.keys) {
                    if (key == "backspace" && cancelLastQueuedPrintable(now)) continue
                    echo.queue(TermInput.Send.Keys(listOf(key)), now)
                    append(listOf(key), null)
                }
                send is TermInput.Send.Keys -> {
                    echo.queue(send, now)
                    append(send.keys, batchTag)
                }
                send is TermInput.Send.Paste -> {
                    echo.queue(send, now)
                    pending.addLast(Batch(send, batchTag))
                }
            }
        }
    }

    /** Removes and returns the next batch to send, marking its entries in flight. */
    fun popNext(): Batch? {
        val batch = pending.removeFirstOrNull() ?: return null
        echo.sending(if (batch.send is TermInput.Send.Keys) batch.send.keys.size else 1)
        return batch
    }

    fun delivered(now: Long) = echo.delivered(now)

    fun settle(now: Long) = echo.settle(now)

    /** Drops every unsent batch and clears the echo, returning the tags of dropped batches. */
    fun failAll(): List<Int> {
        val tags = pending.mapNotNull { it.tag }
        pending.clear()
        echo.clear()
        return tags
    }

    private fun cancelLastQueuedPrintable(now: Long): Boolean {
        val last = pending.lastOrNull() ?: return false
        val send = last.send
        if (last.tag != null || send !is TermInput.Send.Keys) return false
        val key = send.keys.lastOrNull() ?: return false
        if (!TermEcho.isCancellableKey(key)) return false
        val rest = send.keys.dropLast(1)
        pending.removeLast()
        if (rest.isNotEmpty()) pending.addLast(Batch(TermInput.Send.Keys(rest)))
        echo.cancelLastQueued(now)
        return true
    }

    private fun append(keys: List<String>, tag: Int?) {
        val last = pending.lastOrNull()
        val send = last?.send
        if (last != null && last.tag == null && send is TermInput.Send.Keys && send.keys.size + keys.size <= TermInput.MAX_KEYS) {
            pending.removeLast()
            pending.addLast(Batch(TermInput.Send.Keys(send.keys + keys), tag))
        } else {
            pending.addLast(Batch(TermInput.Send.Keys(keys), tag))
        }
    }
}
