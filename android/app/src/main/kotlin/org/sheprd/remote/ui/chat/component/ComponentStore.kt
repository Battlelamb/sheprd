package org.sheprd.remote.ui.chat.component

import android.os.Handler
import android.os.Looper
import androidx.compose.runtime.Stable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableLongStateOf
import androidx.compose.runtime.mutableStateMapOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import kotlinx.coroutines.flow.Flow
import kotlinx.coroutines.flow.MutableSharedFlow
import kotlinx.coroutines.flow.filter
import kotlinx.serialization.json.JsonElement
import org.sheprd.luau.ComponentWorker
import org.sheprd.luau.Shown
import org.sheprd.model.PaneKey
import org.sheprd.remote.ui.chat.ChatDrafts

/** Where a component shows: its chat, and its fence's row there. */
internal data class ComponentKey(val chat: PaneKey, val row: String)

/** What one component shows, and what the person left in it. */
@Stable
internal class ComponentSlot(val source: String, internal val run: Long, showsCode: Boolean) {
    var shown: Shown by mutableStateOf(Shown.Starting)
        internal set

    /** Whether the person asked for its source instead. */
    var showsCode: Boolean by mutableStateOf(showsCode)

    /** Messages it has not drawn an answer to yet. */
    internal var waiting by mutableIntStateOf(0)
    val busy: Boolean get() = waiting > 0

    /**
     * Answers drawn so far. A message sent and answered within one frame
     * leaves [busy] as it was, so controls watch this to take what was drawn.
     */
    var answers by mutableLongStateOf(0L)
        internal set

    /** The controls a person changes, by `id`; kept here so scrolling away loses nothing. */
    private val fields = HashMap<String, Field<*>>()

    @Suppress("UNCHECKED_CAST")
    fun <T : Any> field(id: String, drawn: T): Field<T> {
        val kept = fields[id]
        if (kept != null && kept.value::class == drawn::class) return kept as Field<T>
        return Field(drawn).also { fields[id] = it }
    }
}

/**
 * Chats' components, kept outside the screens that draw them, so a list that
 * scrolls one away, a rotation, or leaving the chat does not start it over.
 * Their states live on a [ComponentWorker]; this holds what they last drew.
 * Used from the main thread.
 *
 * [onSent] takes the text a component offers after a tap.
 */
internal class ComponentStore(private val onSent: (ComponentKey, String) -> Unit) : AutoCloseable {
    private val main = Handler(Looper.getMainLooper())
    private val slots = mutableStateMapOf<ComponentKey, ComponentSlot>()

    /** The keys in [slots], the one shown anew longest ago first. */
    private val order = LinkedHashSet<ComponentKey>()
    private var runs = 0L

    /** The chats a screen shows, once for each that does. */
    private val onScreen = mutableListOf<PaneKey>()
    private val worker = ComponentWorker<ComponentKey>(
        onShown = { key, run, shown, answers ->
            current(key, run) { slot ->
                slot.shown = shown
                if (answers) {
                    slot.waiting -= 1
                    slot.answers += 1
                } else if (shown !is Shown.Drawn) slot.waiting = 0
            }
        },
        onSent = { key, run, text -> current(key, run) { onSent(key, text) } },
    )

    /** What [key] shows, or null before [show] gave it [source]. */
    fun slot(key: ComponentKey, source: String): ComponentSlot? = slots[key]?.takeIf { it.source == source }

    /** Loads [source] at [key], unless it already runs there. */
    fun show(key: ComponentKey, source: String) {
        if (slot(key, source) == null) load(key, source, slots[key]?.showsCode ?: false)
    }

    /** Runs the component at [key] again from the start, as after a pause or an error. */
    fun restart(key: ComponentKey) {
        slots[key]?.let { load(key, it.source, showsCode = false) }
    }

    /** Hands a control's message to the component at [key]. */
    fun send(key: ComponentKey, msg: JsonElement) {
        val slot = slots[key] ?: return
        slot.waiting += 1
        worker.send(key, msg)
    }

    /** A screen shows [chat] now, so its components' timers run. */
    fun enter(chat: PaneKey) {
        onScreen += chat
        tellWorker()
    }

    /** That screen went; timers wait until another shows [chat]. */
    fun leave(chat: PaneKey) {
        onScreen -= chat
        tellWorker()
    }

    private fun tellWorker() {
        val chats = onScreen.toSet()
        worker.show { it.chat in chats }
    }

    /** Drops [chat]'s components that are not in [rows] any more. */
    fun retain(chat: PaneKey, rows: Set<String>) {
        order.filter { it.chat == chat && it.row !in rows }.forEach(::drop)
    }

    override fun close() {
        worker.close()
        slots.clear()
        order.clear()
    }

    private fun load(key: ComponentKey, source: String, showsCode: Boolean) {
        runs += 1
        slots[key] = ComponentSlot(source, runs, showsCode).apply { waiting = 1 }
        order.remove(key)
        order.add(key)
        if (order.size > MAX_SLOTS) drop(order.first())
        worker.load(key, runs, source)
    }

    private fun drop(key: ComponentKey) {
        order.remove(key)
        slots.remove(key)
        worker.drop(key)
    }

    /** On the main thread, unless [key] was loaded again or dropped since [run]. */
    private fun current(key: ComponentKey, run: Long, change: (ComponentSlot) -> Unit) {
        main.post { slots[key]?.takeIf { it.run == run }?.let(change) }
    }

    companion object {
        /** Components remembered at once, across chats; only [ComponentWorker.MAX_RUNNING] of them run. */
        private const val MAX_SLOTS = 64
    }
}

/** The chats' components, for the life of the app process, as [ChatDrafts]. */
internal object ChatComponents {
    private val offered = MutableSharedFlow<PaneKey>(extraBufferCapacity = 8)

    /** Puts what a component offers in its chat's message box: the person sends it. */
    val store = ComponentStore { key, text ->
        ChatDrafts.update(key.chat) { it.copy(text = withResult(it.text, text)) }
        offered.tryEmit(key.chat)
    }

    /** Emits each time a result joins [chat]'s message box. */
    fun offered(chat: PaneKey): Flow<PaneKey> = offered.filter { it == chat }
}

/** [draft] with [result] after it. */
internal fun withResult(draft: String, result: String): String = if (draft.isBlank()) result else "$draft\n\n$result"
