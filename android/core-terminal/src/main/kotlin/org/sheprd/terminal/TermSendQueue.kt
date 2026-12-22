package org.sheprd.terminal

/**
 * Pending outgoing terminal requests paired with [TermEcho] (iOS
 * `TermSendQueue`): batches adjacent keys up to [TermInput.MAX_KEYS], and
 * cancels an unsent printable character locally when a plain backspace
 * arrives before it is sent. One request is in flight at a time; the
 * caller takes the next batch only after the last one answered.
 *
 * Input typed while the computer is unreachable waits here, in memory only
 * and at most [MAX_WAITING] bytes of it. It goes by itself when the terminal
 * is back within [EXPIRY_MS] of the oldest of it; later, or once a request
 * may have been lost, it is [held] until the person sends or discards it, so
 * a stale key never runs by surprise. Times are monotonic milliseconds that
 * keep counting while the phone sleeps.
 */
class TermSendQueue {
    enum class Hold {
        /** It waited longer than [EXPIRY_MS]. */
        STALE,

        /** The request before it may or may not have arrived. */
        UNSURE,
    }

    /** [at] is when its oldest input was typed, and [waited] whether it had to wait for the computer. */
    data class Batch(val send: TermInput.Send, val tag: Int? = null, val at: Long = 0, val waited: Boolean = false) {
        internal val bytes: Int = size(send)
    }

    private val pending = ArrayDeque<Batch>()
    private var sentAt = 0L

    /** The last request never left the phone though the link looked up; new input or a change of the link tries again. */
    private var stalled = false

    /** What the request out was typed for is gone, so its input must not wait again. */
    private var disowned = false

    /** Whether the input of the request out had to wait, or the link dropped since it was taken. */
    var outWaited = false
        private set

    val echo = TermEcho()

    var link: TermLink = TermLink.UP
        private set

    /** Why what is pending goes only if the person says so, or null when it is not held. */
    var hold: Hold? = null
        private set

    val held: Boolean get() = hold != null

    /** How many keys are pending. */
    val pendingKeys: Int get() = pending.sumOf { (it.send as? TermInput.Send.Keys)?.keys?.size ?: 0 }

    val isEmpty: Boolean get() = pending.isEmpty()

    /** Snapshot of what is queued, for tests. */
    val queued: List<Batch> get() = pending.toList()

    /** Whether input is pending that cannot go now. */
    val waiting: Boolean get() = !isEmpty && blocked

    /** When what waits stops going by itself, or null when nothing waits or it is [held] already. */
    val expiresAt: Long? get() = pending.firstOrNull()?.takeIf { it.waited && !held }?.let { it.at + EXPIRY_MS }

    private val blocked: Boolean
        get() = held || stalled || link == TermLink.DOWN || link == TermLink.SYNCING

    /** Whether [sends] may be queued: what waits is bounded, though a backspace may always take a character back. */
    fun accepts(sends: List<TermInput.Send>): Boolean {
        if (!blocked) return true
        if (sends == BACKSPACE && cancellable() != null) return true
        return pending.sumOf { it.bytes } + sends.sumOf(::size) <= MAX_WAITING
    }

    /**
     * Queues [sends] at [now]. A plain `backspace` cancels the trailing queued
     * printable character instead of sending both; [tag] marks the last send,
     * whose delivery a caller waits on.
     */
    fun enqueue(sends: List<TermInput.Send>, now: Long, tag: Int? = null) {
        val waited = blocked
        stalled = false
        sends.forEachIndexed { index, send ->
            val batchTag = if (index == sends.lastIndex) tag else null
            when {
                send is TermInput.Send.Keys && batchTag == null -> for (key in send.keys) {
                    if (key == "backspace" && cancelLastQueuedPrintable(now)) continue
                    echo.queue(TermInput.Send.Keys(listOf(key)), now)
                    append(Batch(TermInput.Send.Keys(listOf(key)), null, now, waited))
                }
                else -> {
                    echo.queue(send, now)
                    append(Batch(send, batchTag, now, waited))
                }
            }
        }
    }

    /** The link changed; what is pending when it goes down waits, and an ended terminal is nothing to wait for. Returns the tags of dropped batches. */
    fun relink(link: TermLink): List<Int> {
        if (link == this.link) return emptyList()
        this.link = link
        stalled = false
        return when (link) {
            TermLink.DOWN -> {
                outWaited = true
                markWaited()
                emptyList()
            }
            TermLink.ENDED -> dropWaiting()
            else -> emptyList()
        }
    }

    /**
     * What the input was typed for is gone: drops everything when some of it
     * had to wait, and keeps a request out that did from waiting again.
     * Ordinary online typing goes on. Returns the tags of dropped batches.
     */
    fun dropWaiting(): List<Int> {
        if (outWaited) disowned = true
        return if (hasWaited) failAll() else emptyList()
    }

    /** Whether any pending input had to wait. */
    val hasWaited: Boolean get() = pending.any { it.waited }

    /** Removes and returns the next batch to send at [now], marking its entries in flight; null when nothing may go. */
    fun popNext(now: Long): Batch? {
        expire(now)
        if (blocked) return null
        val batch = pending.removeFirstOrNull() ?: return null
        echo.sending(if (batch.send is TermInput.Send.Keys) batch.send.keys.size else 1)
        sentAt = now
        disowned = false
        outWaited = batch.waited
        return batch
    }

    /** Holds what has waited longer than [EXPIRY_MS]. */
    fun expire(now: Long) {
        if (expiresAt?.let { now > it } == true) hold(Hold.STALE)
    }

    /** The computer took the request out. An answer that took too long, as when the phone slept, leaves the rest stale. */
    fun delivered(now: Long) {
        echo.delivered(now)
        if (now - sentAt > EXPIRY_MS) hold(Hold.STALE)
    }

    /**
     * The request out, [batch], never left the phone: it waits again, before
     * all else, and this answers true, unless its input was dropped meanwhile.
     */
    fun unsent(batch: Batch): Boolean {
        if (disowned) {
            echo.lost()
            return false
        }
        echo.unsent()
        pending.addFirst(batch.copy(waited = true))
        markWaited()
        stalled = true
        return true
    }

    /** The request out may have reached the terminal: it is never sent again, and what follows it is [held]. */
    fun lost() {
        echo.lost()
        hold(Hold.UNSURE)
    }

    /** The person asked for what is held to go, so it counts as typed at [now]; it goes only once the computer shows what it goes to. */
    fun release(now: Long) {
        if (link != TermLink.UP) return
        hold = null
        stalled = false
        pending.indices.forEach { pending[it] = pending[it].copy(at = now, waited = false) }
    }

    fun settle(now: Long) = echo.settle(now)

    /** Drops every unsent batch and clears the echo, returning the tags of dropped batches. */
    fun failAll(): List<Int> {
        val tags = pending.mapNotNull { it.tag }
        pending.clear()
        echo.clear()
        hold = null
        stalled = false
        disowned = true
        return tags
    }

    private fun hold(why: Hold) {
        if (pending.isEmpty()) return
        markWaited()
        hold = why
    }

    private fun markWaited() = pending.indices.forEach { pending[it] = pending[it].copy(waited = true) }

    /** The trailing queued batch when its last key is a character a backspace takes back. */
    private fun cancellable(): Batch? = pending.lastOrNull()?.takeIf { last ->
        last.tag == null && last.send is TermInput.Send.Keys && last.send.keys.lastOrNull()?.let(TermEcho::isCancellableKey) == true
    }

    private fun cancelLastQueuedPrintable(now: Long): Boolean {
        val last = cancellable() ?: return false
        val rest = (last.send as TermInput.Send.Keys).keys.dropLast(1)
        pending.removeLast()
        if (rest.isNotEmpty()) pending.addLast(last.copy(send = TermInput.Send.Keys(rest))) else if (pending.isEmpty()) hold = null
        echo.cancelLastQueued(now)
        return true
    }

    private fun append(batch: Batch) {
        val last = pending.lastOrNull()
        val before = (last?.send as? TermInput.Send.Keys)?.keys
        val keys = (batch.send as? TermInput.Send.Keys)?.keys
        if (last != null && last.tag == null && before != null && keys != null && before.size + keys.size <= TermInput.MAX_KEYS) {
            pending.removeLast()
            pending.addLast(last.copy(send = TermInput.Send.Keys(before + keys), tag = batch.tag))
        } else {
            pending.addLast(batch)
        }
    }

    companion object {
        /** How long waiting input still goes by itself. */
        const val EXPIRY_MS = 30_000L

        /** The most UTF-8 bytes of input taken while it cannot be sent. */
        const val MAX_WAITING = 4 * 1024

        private val BACKSPACE = listOf(TermInput.Send.Keys(listOf("backspace")))

        private fun size(send: TermInput.Send): Int = when (send) {
            is TermInput.Send.Keys -> send.keys.sumOf { it.toByteArray().size }
            is TermInput.Send.Paste -> send.text.toByteArray().size
        }
    }
}
