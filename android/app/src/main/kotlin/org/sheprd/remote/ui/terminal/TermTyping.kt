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
import org.sheprd.terminal.TermSendQueue

/**
 * Sends what is typed into one terminal, in order (iOS `TermTyping`): one
 * request at a time, with keys typed meanwhile gathered into the next, so
 * fast typing neither reorders nor floods the computer. Main thread only.
 *
 * It sends from its own [scope], not the screen's, so leaving the terminal
 * while a request is out still delivers everything typed before, in order;
 * the drain ends once the queue is empty or a request fails.
 */
@Stable
internal class TermTyping(
    /** Sends one request to the terminal; returns why it failed, or null. */
    private val send: suspend (TermInput.Send) -> String?,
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

    private val queue = TermSendQueue()
    private val callbacks = HashMap<Int, (Boolean) -> Unit>()
    private var nextTag = 0
    private var draining = false
    private var settling: Job? = null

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

    private fun tooLong(text: String): Boolean {
        if (text.length <= TermInput.MAX_PASTED / 4 || text.toByteArray().size <= TermInput.MAX_PASTED) return false
        problem = "That text is too long to paste; the limit is 1 MB."
        return true
    }

    private fun enqueue(sends: List<TermInput.Send>, done: ((Boolean) -> Unit)? = null) {
        if (sends.isEmpty()) return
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
        if (draining) return
        draining = true
        scope.launch {
            try {
                drain()
            } finally {
                draining = false
            }
        }
    }

    private suspend fun drain() {
        while (true) {
            val batch = queue.popNext() ?: return
            refresh()
            val error = send(batch.send)
            if (error == null) {
                problem = null
                queue.delivered(now())
                batch.tag?.let { callbacks.remove(it)?.invoke(true) }
                scheduleSettle()
            } else {
                // What failed is dropped rather than replayed later into a screen that has moved on.
                problem = error
                batch.tag?.let { callbacks.remove(it)?.invoke(false) }
                queue.failAll().forEach { callbacks.remove(it)?.invoke(false) }
            }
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

    private fun refresh() {
        echo = queue.echo.text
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
