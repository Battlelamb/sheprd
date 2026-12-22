package org.sheprd.terminal

/**
 * An input method's composition (Pinyin, Kana, Hangul) in the terminal's
 * keyboard, as Android's `InputConnection` reports it: composing text stays
 * on the phone until the input method commits, and only committed text is
 * typed into the pane (iOS `TermComposition`).
 */
class TermComposition {
    /** What the input method is composing, not yet typed. */
    var marked: String = ""
        private set

    /** `setComposingText`: the composing text replaced; nothing is typed yet. */
    fun compose(text: CharSequence) {
        marked = text.toString()
    }

    /** `commitText`: the committed text replaces what was composing; returns the text to type. */
    fun commit(text: CharSequence): String? {
        marked = ""
        return text.toString().ifEmpty { null }
    }

    /** `finishComposingText`: the composing text, committed as it stands. */
    fun finish(): String? {
        val text = marked
        marked = ""
        return text.ifEmpty { null }
    }

    /** Hiding the keyboard drops what is still being composed. */
    fun clear() {
        marked = ""
    }

    /**
     * Whether the pane should get a backspace: while composing, it deletes
     * the last character of the composing text instead.
     */
    fun deleteBackward(): Boolean {
        if (marked.isEmpty()) return true
        marked = TermInput.graphemes(marked).dropLast(1).joinToString("")
        return false
    }
}

/** What dictation into a terminal pastes once it stops: what was heard, trimmed, or nothing (iOS `TermDictationPaste`). */
object TermDictation {
    fun pasted(heard: String): String? = heard.trim().ifEmpty { null }
}
