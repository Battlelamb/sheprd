package org.sheprd.terminal

import kotlin.math.abs
import kotlin.math.max

/**
 * The arrow joystick key: dragged past [DEAD_ZONE], it sends the arrow of the
 * drag's larger axis, then repeats it, faster the further the finger is.
 * Lengths are in dp, times in milliseconds. One drag at a time.
 */
class TermJoystick {
    enum class Direction(val key: String) { UP("up"), DOWN("down"), LEFT("left"), RIGHT("right") }

    /** Where the drag points, or null while the finger rests near where it began. */
    var direction: Direction? = null
        private set
    private var travel = 0f
    private var sentAt: Long? = null

    /** Whether the arrow due was not sent since the direction changed. */
    private var fresh = false

    /** The finger is [dx], [dy] from where it went down. Returns whether it now points another way. */
    fun drag(dx: Float, dy: Float): Boolean {
        travel = max(abs(dx), abs(dy))
        val next = when {
            travel <= DEAD_ZONE -> null
            abs(dx) > abs(dy) -> if (dx > 0) Direction.RIGHT else Direction.LEFT
            else -> if (dy > 0) Direction.DOWN else Direction.UP
        }
        if (next == direction) return false
        direction = next
        fresh = next != null
        return next != null
    }

    /** How long until the next arrow is due, or null while none is. */
    fun waitMs(now: Long): Long? {
        if (direction == null) return null
        val last = sentAt ?: return 0
        // A new direction answers at once, though never faster than the fastest repeat.
        return (last + (if (fresh) FASTEST_MS else intervalMs(travel)) - now).coerceAtLeast(0)
    }

    /** The arrow to send now, if one is due. */
    fun take(now: Long): Direction? {
        if (waitMs(now) != 0L) return null
        sentAt = now
        fresh = false
        return direction
    }

    /** The finger lifted, or the drag was taken away. */
    fun release() {
        direction = null
        travel = 0f
        sentAt = null
        fresh = false
    }

    companion object {
        const val DEAD_ZONE = 8f
        const val FASTEST_MS = 40L

        /** The pause between arrows with the finger [travel] away. */
        fun intervalMs(travel: Float): Long = (220 - 3 * travel).toLong().coerceAtLeast(FASTEST_MS)
    }
}
