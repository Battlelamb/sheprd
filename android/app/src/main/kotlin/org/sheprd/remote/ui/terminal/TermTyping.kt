package org.sheprd.remote.ui.terminal

import android.os.SystemClock
import androidx.compose.runtime.Stable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import org.sheprd.model.PaneKey
import org.sheprd.terminal.TermEcho
import org.sheprd.terminal.TermInput
import org.sheprd.terminal.TermLink
import org.sheprd.terminal.TermSendQueue
import org.sheprd.terminal.TermSent
import kotlin.math.abs

/**
 * Sends what is typed into one terminal, in order (iOS `TermTyping`): one
 * request at a time, with keys typed meanwhile gathered into the next, so
 * fast typing neither reorders nor floods the computer. Main thread only.
 *
 * It sends from its own [scope], not the screen's, so leaving the terminal
 * while a request is out still delivers everything typed before, in order.
 * What is typed while the computer is unreachable waits ([TermSendQueue]) for
 * as long as the terminal stays open, and goes by itself, or once the person
 * calls [sendHeld], as the queue's rule says; [leave] discards it.
 */
@Stable
internal class TermTyping(
    /** Sends one request to the terminal; returns what became of it. */
    private val send: suspend (TermInput.Send) -> TermSent,
    private val scope: CoroutineScope = CoroutineScope(SupervisorJob() + Dispatchers.Main.immediate),
    private val now: () -> Long = SystemClock::elapsedRealtime,
) {
    /** Held by the key row: ctrl and alt for the next key, shift until tapped off. */
    var modifiers by mutableStateOf(TermInput.Modifiers.NONE)

    /** Why the last request failed, until one succeeds. */
    var problem by mutableStateOf<String?>(null)
        private set

    /** What was typed but is not on the screen yet. */
    var echo by mutableStateOf("")
        private set

    /** What an input method is composing, typed once a candidate is picked. */
    var composing by mutableStateOf("")

    /** What was typed waits for the computer. */
    var waiting by mutableStateOf(false)
        private set

    /** What waits goes only if the person sends it ([sendHeld]) or [discard]s it, for this reason. */
    var hold by mutableStateOf<TermSendQueue.Hold?>(null)
        private set

    /** Whether the computer is connected, so held input can be sent. */
    var connected by mutableStateOf(true)
        private set

    private val queue = TermSendQueue()
    private val callbacks = HashMap<Int, (Boolean) -> Unit>()
    private var nextTag = 0
    private var draining = false
    private var settling: Job? = null
    private var expiring: Job? = null

    /** Whether a screen shows the terminal; without one nobody could send or discard what waits. */
    private var open = true

    /** Typed text, with the held modifiers, which are then released. The keyboard has applied its own shift. */
    fun type(text: String) {
        if (tooLong(text)) return
        enqueue(TermInput.sends(text, modifiers.withoutShift()))
        modifiers = modifiers.afterKey
    }

    /** A named key (`esc`, `up`) or a combination (`ctrl+c`), with the held modifiers added. */
    fun press(name: String) {
        enqueue(listOf(TermInput.Send.Keys(listOf(TermInput.pressed(name, modifiers)))))
        modifiers = modifiers.afterKey
    }

    /**
     * Moves the cursor [steps] cells, negative for left, with a latched shift;
     * a held ctrl or alt stays for the next key. A swipe outruns a slow link,
     * so what does not fit in one request is dropped.
     */
    fun move(steps: Int) {
        val count = abs(steps).coerceAtMost(TermInput.MAX_KEYS - queue.pendingKeys)
        if (count <= 0) return
        val key = TermInput.pressed(if (steps < 0) "left" else "right", modifiers.afterKey)
        enqueue(listOf(TermInput.Send.Keys(List(count) { key })))
    }

    /**
     * Pastes [text] whole, over as many requests as it takes; text past what
     * one paste may send is refused rather than cut off. [done] hears whether
     * all of it reached the terminal.
     */
    fun paste(text: String, done: ((Boolean) -> Unit)? = null) {
        if (text.isEmpty()) return
        if (tooLong(text)) {
            done?.invoke(false)
            return
        }
        enqueue(TermInput.pastes(text), done)
    }

    /** Still sending what was typed, or holding some to send. */
    val busy: Boolean get() = draining || !queue.isEmpty

    /** A screen shows the terminal, unlocked. */
    fun enter() {
        open = true
    }

    /** The terminal was left or the app locked: what waits is discarded, while what is being sent still arrives. */
    fun leave() {
        open = false
        if (queue.waiting) discard()
    }

    /** The way to the terminal changed. */
    fun relink(link: TermLink) {
        queue.relink(link).forEach(::dropped)
        connected = link != TermLink.DOWN
        refresh()
        startDrain()
    }

    /** Sends what is on [hold], now that the person asked for it. */
    fun sendHeld() {
        problem = null
        queue.release(now())
        refresh()
        startDrain()
    }

    /** What ran in the terminal ended: what waits was typed for it, and must not reach what follows. */
    fun programEnded() {
        if (!queue.waiting) return
        discard()
        problem = "The program this was typed for has ended, so it was not sent."
    }

    /** Drops everything not sent yet. */
    fun discard() {
        problem = null
        dropAll()
        refresh()
    }

    private fun tooLong(text: String): Boolean {
        if (text.length <= TermInput.MAX_PASTED / 4 || text.toByteArray().size <= TermInput.MAX_PASTED) return false
        problem = "That text is too long to paste; the limit is 1 MB."
        return true
    }

    private fun enqueue(sends: List<TermInput.Send>, done: ((Boolean) -> Unit)? = null) {
        if (sends.isEmpty()) return
        if (!queue.accepts(sends)) {
            problem = "Too much is waiting to be sent. Wait for the computer, or discard it."
            done?.invoke(false)
            return
        }
        val tag = done?.let {
            nextTag += 1
            callbacks[nextTag] = it
            nextTag
        }
        queue.enqueue(sends, now(), tag)
        refresh()
        if (queue.isEmpty) {
            if (queue.echo.allTaken) scheduleSettle()
            return
        }
        startDrain()
    }

    private fun startDrain() {
        if (draining || queue.isEmpty || queue.waiting) return
        draining = true
        scope.launch {
            try {
                drain()
            } finally {
                draining = false
                refresh()
            }
        }
    }

    private suspend fun drain() {
        while (true) {
            val batch = queue.popNext(now()) ?: return
            refresh()
            val sent = send(batch.send)
            when (sent) {
                TermSent.Delivered -> {
                    problem = null
                    queue.delivered(now())
                    batch.tag?.let { callbacks.remove(it)?.invoke(true) }
                    scheduleSettle()
                }
                // It waits again, and goes with the rest once the computer is back.
                is TermSent.NotSent -> queue.unsent(batch)
                // It may have run, so it is not sent twice; what follows it is the person's to decide.
                is TermSent.Unknown -> {
                    queue.lost()
                    batch.tag?.let(::dropped)
                }
                is TermSent.Refused -> {
                    batch.tag?.let(::dropped)
                    dropAll()
                }
            }
            if (sent is TermSent.Failed) {
                if (!open || queue.link == TermLink.ENDED) dropAll()
                // Input that waits again has its own notice.
                if (sent !is TermSent.NotSent || queue.isEmpty) problem = sent.reason
            }
            // A link that went down, or an answer that came late, stops what is left; nobody is there to ask.
            if (!open && queue.waiting) dropAll()
            refresh()
        }
    }

    private fun scheduleSettle() {
        settling?.cancel()
        settling = scope.launch {
            delay(TermEcho.QUIET_MS)
            queue.settle(now())
            refresh()
        }
    }

    private fun dropAll() = queue.failAll().forEach(::dropped)

    private fun dropped(tag: Int) {
        callbacks.remove(tag)?.invoke(false)
    }

    private fun refresh() {
        echo = queue.echo.text
        waiting = queue.waiting
        hold = queue.hold
        expiring?.cancel()
        // The delay may run long while the phone sleeps; the queue checks the time again before it sends.
        expiring = queue.expiresAt?.let { at ->
            scope.launch {
                delay((at - now()).coerceAtLeast(0) + 1)
                queue.expire(now())
                refresh()
            }
        }
    }

    companion object {
        private val live = HashMap<PaneKey, TermTyping>()

        /**
         * The pane's typing: the one an earlier screen of it is still sending
         * from, so reopening the pane queues behind what it took, else [make]'s.
         * Main thread only.
         */
        fun forPane(key: PaneKey, make: () -> TermTyping): TermTyping {
            live.values.removeAll { !it.busy }
            live[key]?.let { return it }
            return make().also { live[key] = it }
        }
    }
}
