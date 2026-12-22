package org.sheprd.terminal

/**
 * What tapping ctrl, alt, or shift on the key row does. Ctrl and alt: a tap
 * holds the key for the next one, a second tap within [LOCK_MS] locks it for
 * every key until it is tapped again, and a later tap releases it. Shift
 * latches until it is tapped again. Times are milliseconds.
 */
class TermModifierTaps {
    enum class Key { CTRL, ALT, SHIFT }

    /** The key tapped into being held last, and when. */
    private var last: Pair<Key, Long>? = null

    fun tap(key: Key, held: TermInput.Modifiers, now: Long): TermInput.Modifiers {
        val again = last?.let { (tapped, at) -> tapped == key && now - at <= LOCK_MS } == true
        last = null
        return when (key) {
            Key.SHIFT -> held.copy(shift = !held.shift)
            Key.CTRL -> next(key, held.ctrl, held.ctrlLocked, again, now) { on, locked -> held.copy(ctrl = on, ctrlLocked = locked) }
            Key.ALT -> next(key, held.alt, held.altLocked, again, now) { on, locked -> held.copy(alt = on, altLocked = locked) }
        }
    }

    private fun next(
        key: Key,
        on: Boolean,
        locked: Boolean,
        again: Boolean,
        now: Long,
        set: (on: Boolean, locked: Boolean) -> TermInput.Modifiers,
    ): TermInput.Modifiers = when {
        !on -> set(true, false).also { last = key to now }
        !locked && again -> set(true, true)
        else -> set(false, false)
    }

    companion object {
        /** How soon a second tap locks. */
        const val LOCK_MS = 350L
    }
}
