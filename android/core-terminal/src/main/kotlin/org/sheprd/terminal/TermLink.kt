package org.sheprd.terminal

/** The way from this phone to one terminal, as its typing needs to know it. */
enum class TermLink {
    /** The computer is connected and has shown this terminal, and listed what runs in it, since. */
    UP,

    /** The computer is connected, but has not shown and listed this terminal since: what runs in it may have changed, so typed input still waits. */
    SYNCING,

    /** The computer is not connected: typed input waits on the phone. */
    DOWN,

    /** The computer refuses the terminal or is no longer paired: nothing may wait for it. */
    ENDED;

    companion object {
        /**
         * [paired] and [online] are the computer's, [shown] whether it sent
         * this terminal's screen and its list of panes since it connected,
         * and [refused] whether it refused to show it.
         */
        fun of(paired: Boolean, online: Boolean, shown: Boolean, refused: Boolean): TermLink = when {
            !paired -> ENDED
            !online -> DOWN
            refused -> ENDED
            shown -> UP
            else -> SYNCING
        }
    }
}

/** What became of one request of terminal input. */
sealed class TermSent {
    data object Delivered : TermSent()

    /** Failed; [reason] is what to tell the person. */
    sealed class Failed : TermSent() {
        abstract val reason: String
    }

    /** It never left the phone, so it is safe to send again. */
    data class NotSent(override val reason: String) : Failed()

    /** The computer answered that it did not take it. */
    data class Refused(override val reason: String) : Failed()

    /** It may have reached the terminal, so it is never sent again by itself. */
    data class Unknown(override val reason: String) : Failed()
}
