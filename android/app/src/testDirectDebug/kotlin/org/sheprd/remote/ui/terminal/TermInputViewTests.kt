package org.sheprd.remote.ui.terminal

import android.app.Application
import android.view.inputmethod.EditorInfo
import androidx.test.core.app.ApplicationProvider
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import org.junit.Assert.assertEquals
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import org.sheprd.terminal.TermInput
import org.sheprd.terminal.TermLink
import org.sheprd.terminal.TermSent

@RunWith(RobolectricTestRunner::class)
@Config(application = Application::class, sdk = [35])
class TermInputViewTests {
    private fun typing(sent: MutableList<String>) = TermTyping(
        send = { input, _ ->
            sent += (input as TermInput.Send.Keys).keys
            TermSent.Delivered
        },
        scope = CoroutineScope(Dispatchers.Unconfined),
    ).apply { relink(TermLink.UP) }

    @Test
    fun aKeyboardsDeletionCountsOnlyWhatItTypedInThisTerminal() {
        val first = mutableListOf<String>()
        val second = mutableListOf<String>()
        val view = TermInputView(ApplicationProvider.getApplicationContext())
        view.attach(typing(first))
        view.onCreateInputConnection(EditorInfo()).commitText("0123456789", 1)
        view.attach(typing(second))
        view.onCreateInputConnection(EditorInfo()).deleteSurroundingText(5, 0)
        assertEquals(10, first.size)
        assertEquals(listOf("backspace"), second)
    }
}
