package org.sheprd.remote.ui.terminal

import android.content.Context
import android.os.Build
import android.text.InputType
import android.view.KeyCharacterMap
import android.view.KeyEvent
import android.view.View
import android.view.inputmethod.BaseInputConnection
import android.view.inputmethod.EditorInfo
import android.view.inputmethod.ExtractedText
import android.view.inputmethod.ExtractedTextRequest
import android.view.inputmethod.InputConnection
import android.view.inputmethod.InputMethodManager
import org.sheprd.terminal.TermComposition
import org.sheprd.terminal.TermCursor
import org.sheprd.terminal.TermInput

/**
 * An invisible view that owns the keyboard (iOS `TermInputView`): software
 * keys arrive through its [InputConnection] as committed text, and a hardware
 * keyboard's arrows, Escape, Tab, function keys, and Control or Alt chords as
 * key events. Input methods compose locally ([TermComposition]) and type
 * only what they commit, so CJK keyboards work while autocorrect, suggestions,
 * and auto-capitals stay off. A keyboard that moves the cursor, as Gboard
 * does on a spacebar swipe, presses the arrows ([TermCursor]).
 */
internal class TermInputView(context: Context) : View(context) {
    var typing: TermTyping? = null
        private set

    /** Pastes the clipboard: Ctrl+Shift+V, or Paste from the keyboard's clipboard. */
    var onPaste: () -> Unit = {}

    /** Page Up and Page Down scroll the terminal's history a page, as other terminals do. */
    var onPage: (up: Boolean) -> Unit = {}

    private val composition = TermComposition()
    private var cursor = TermCursor()

    /** Edits the input method has open; it hears of the cursor once they end. */
    private var batches = 0

    init {
        isFocusable = true
        isFocusableInTouchMode = true
    }

    /** Types into [next] from now on; what the keyboard was composing and had typed for another terminal is forgotten, while it stays up. */
    fun attach(next: TermTyping) {
        val before = typing
        if (before === next) return
        if (before != null) dropComposition()
        typing = next
        cursor = TermCursor()
        if (before != null) imm().restartInput(this)
    }

    override fun onCheckIsTextEditor(): Boolean = true

    override fun onCreateInputConnection(outAttrs: EditorInfo): InputConnection {
        // Plain text keeps the Chinese, Japanese, and Korean keyboards that a
        // password variation would switch away from; no suggestions means no
        // autocorrect, and no caps flags means no auto-capitals.
        outAttrs.inputType = InputType.TYPE_CLASS_TEXT or InputType.TYPE_TEXT_FLAG_NO_SUGGESTIONS
        outAttrs.imeOptions = EditorInfo.IME_FLAG_NO_FULLSCREEN or EditorInfo.IME_FLAG_NO_EXTRACT_UI or
            EditorInfo.IME_FLAG_NO_ENTER_ACTION or EditorInfo.IME_ACTION_NONE
        batches = 0
        outAttrs.initialSelStart = cursor.position
        outAttrs.initialSelEnd = cursor.position
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) {
            val before = cursor.before(TermCursor.ROOM, "")
            outAttrs.setInitialSurroundingSubText(before + cursor.after(TermCursor.ROOM), cursor.position - before.length)
        }
        return Connection()
    }

    fun showKeyboard() {
        requestFocus()
        imm().showSoftInput(this, 0)
    }

    fun hideKeyboard() {
        dropComposition()
        imm().hideSoftInputFromWindow(windowToken, 0)
    }

    private fun imm() = context.getSystemService(InputMethodManager::class.java)

    private fun dropComposition() {
        composition.clear()
        typing?.composing = ""
    }

    private fun commit(text: CharSequence) {
        composition.commit(text)?.let(::typed)
        typing?.composing = ""
        reportCursor()
    }

    private fun typed(text: String) {
        cursor.committed(text)
        typing?.type(text)
    }

    private fun deleteBackward() {
        if (composition.deleteBackward()) {
            cursor.deleted()
            typing?.press("backspace")
        }
        typing?.composing = composition.marked
        reportCursor()
    }

    /** Tells the input method where the cursor is, as an editor must after every change. */
    private fun reportCursor() {
        if (batches > 0) return
        val start = cursor.position
        val end = start + composition.marked.length
        val composing = end > start
        imm().updateSelection(this, end, end, if (composing) start else -1, if (composing) end else -1)
    }

    override fun onKeyDown(keyCode: Int, event: KeyEvent): Boolean = handleKey(event) || super.onKeyDown(keyCode, event)

    /** A hardware key press, or one an input method sent as a key event; false leaves it to the system. */
    fun handleKey(event: KeyEvent): Boolean {
        if (event.action != KeyEvent.ACTION_DOWN) return false
        val typing = typing ?: return false
        val modifiers = TermInput.Modifiers(ctrl = event.isCtrlPressed, alt = event.isAltPressed, shift = event.isShiftPressed)
        if (event.isMetaPressed) return false
        if (event.keyCode == KeyEvent.KEYCODE_DEL) {
            if (modifiers.ctrl || modifiers.alt) typing.press(TermInput.named("backspace", modifiers.withoutShift())) else deleteBackward()
            return true
        }
        // While composing, plain arrows, Tab, Enter, and Escape belong to the input method.
        if (composition.marked.isNotEmpty() && !modifiers.ctrl && !modifiers.alt) return false
        when (event.keyCode) {
            KeyEvent.KEYCODE_PAGE_UP, KeyEvent.KEYCODE_PAGE_DOWN -> {
                onPage(event.keyCode == KeyEvent.KEYCODE_PAGE_UP)
                return true
            }
            KeyEvent.KEYCODE_V -> if (modifiers.ctrl && modifiers.shift) {
                onPaste()
                return true
            }
        }
        val named = namedKey(event.keyCode)
        if (named != null) {
            TermInput.hardware(named, null, modifiers, meta = false)?.let(typing::press)
            return true
        }
        val unicode = event.getUnicodeChar(event.metaState and (KeyEvent.META_CTRL_MASK or KeyEvent.META_ALT_MASK).inv())
        if (unicode == 0) return false
        if (unicode and KeyCharacterMap.COMBINING_ACCENT != 0) return false
        val text = String(Character.toChars(unicode))
        if (modifiers.ctrl || modifiers.alt) {
            val base = event.getUnicodeChar(0).takeIf { it != 0 }?.let { String(Character.toChars(it)) } ?: text
            TermInput.hardware(null, base, modifiers, meta = false)?.let(typing::press) ?: return false
            return true
        }
        typing.type(text)
        return true
    }

    private fun namedKey(keyCode: Int): String? = when (keyCode) {
        KeyEvent.KEYCODE_DPAD_UP -> "up"
        KeyEvent.KEYCODE_DPAD_DOWN -> "down"
        KeyEvent.KEYCODE_DPAD_LEFT -> "left"
        KeyEvent.KEYCODE_DPAD_RIGHT -> "right"
        KeyEvent.KEYCODE_ESCAPE -> "esc"
        KeyEvent.KEYCODE_TAB -> "tab"
        KeyEvent.KEYCODE_ENTER, KeyEvent.KEYCODE_NUMPAD_ENTER -> "enter"
        KeyEvent.KEYCODE_SPACE -> "space"
        in KeyEvent.KEYCODE_F1..KeyEvent.KEYCODE_F12 -> "f${keyCode - KeyEvent.KEYCODE_F1 + 1}"
        else -> null
    }

    /** What the input method edits: nothing on the phone but what it composes. */
    private inner class Connection : BaseInputConnection(this@TermInputView, false) {
        override fun commitText(text: CharSequence, newCursorPosition: Int): Boolean {
            commit(text)
            return true
        }

        override fun setComposingText(text: CharSequence, newCursorPosition: Int): Boolean {
            composition.compose(text)
            typing?.composing = composition.marked
            reportCursor()
            return true
        }

        override fun finishComposingText(): Boolean {
            composition.finish()?.let(::typed)
            typing?.composing = ""
            reportCursor()
            return true
        }

        override fun beginBatchEdit(): Boolean {
            batches += 1
            return true
        }

        override fun endBatchEdit(): Boolean {
            if (batches > 0) batches -= 1
            reportCursor()
            return batches > 0
        }

        override fun deleteSurroundingText(beforeLength: Int, afterLength: Int): Boolean {
            val times = if (composition.marked.isEmpty()) cursor.backspaces(beforeLength) else beforeLength.coerceAtMost(TermInput.MAX_KEYS)
            repeat(times) { deleteBackward() }
            return true
        }

        override fun deleteSurroundingTextInCodePoints(beforeLength: Int, afterLength: Int): Boolean =
            deleteSurroundingText(beforeLength, afterLength)

        override fun sendKeyEvent(event: KeyEvent): Boolean {
            if (event.action == KeyEvent.ACTION_DOWN && handleKey(event)) return true
            return event.action == KeyEvent.ACTION_UP || super.sendKeyEvent(event)
        }

        override fun performEditorAction(actionCode: Int): Boolean {
            finishComposingText()
            typing?.press("enter")
            return true
        }

        override fun performContextMenuAction(id: Int): Boolean {
            if (id == android.R.id.paste || id == android.R.id.pasteAsPlainText) onPaste()
            return true
        }

        override fun getCursorCapsMode(reqModes: Int): Int = 0

        // Blank room around the cursor: a keyboard moves it only within text it is told of.
        override fun getTextBeforeCursor(n: Int, flags: Int): CharSequence = cursor.before(n, composition.marked)

        override fun getTextAfterCursor(n: Int, flags: Int): CharSequence = cursor.after(n)

        override fun getSelectedText(flags: Int): CharSequence? = null

        override fun getExtractedText(request: ExtractedTextRequest?, flags: Int): ExtractedText {
            val before = cursor.before(TermCursor.ROOM + composition.marked.length, composition.marked)
            return ExtractedText().apply {
                text = before + cursor.after(TermCursor.ROOM)
                startOffset = cursor.position + composition.marked.length - before.length
                selectionStart = before.length
                selectionEnd = before.length
                partialStartOffset = -1
                partialEndOffset = -1
            }
        }

        override fun setComposingRegion(start: Int, end: Int): Boolean = true

        override fun setSelection(start: Int, end: Int): Boolean {
            typing?.move(cursor.move(start, end, composing = composition.marked.isNotEmpty()))
            reportCursor()
            return true
        }

        override fun closeConnection() {
            dropComposition()
            super.closeConnection()
        }
    }
}
