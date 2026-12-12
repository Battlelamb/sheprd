package org.sheprd.remote.ui.chat

import android.speech.SpeechRecognizer
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Test

class DictationTests {
    private class FakeRecognizer : PhraseRecognizer {
        val phrases = mutableListOf<PhraseListener>()
        var finished = 0
        var cancelled = 0

        override fun listen(listener: PhraseListener) {
            phrases += listener
        }

        override fun finish() {
            finished += 1
        }

        override fun cancel() {
            cancelled += 1
        }
    }

    private val recognizer = FakeRecognizer()
    private var draft = ""
    private val errors = mutableListOf<String>()
    private val dictation = Dictation(recognizer, { draft = it }, { errors += it })

    private fun start(typed: String = "") {
        draft = typed
        dictation.start(draft)
    }

    @Test
    fun `starting shows at once, before anything is heard`() {
        start()
        assertEquals(Dictation.Phase.LISTENING, dictation.phase)
    }

    @Test
    fun `words follow the typed draft and each guess replaces the last`() {
        start("Please")
        recognizer.phrases[0].onGuess("fix")
        assertEquals("Please fix", draft)
        recognizer.phrases[0].onGuess("fix the test")
        assertEquals("Please fix the test", draft)
    }

    @Test
    fun `it keeps listening after a phrase`() {
        start()
        recognizer.phrases[0].onPhrase("Fix the test")
        recognizer.phrases[1].onPhrase("then commit")
        assertEquals("Fix the test then commit", draft)
        assertEquals(Dictation.Phase.LISTENING, dictation.phase)
    }

    @Test
    fun `stopping waits for the last words, then ends`() {
        start()
        recognizer.phrases[0].onGuess("fix")
        dictation.finish()
        assertEquals(Dictation.Phase.FINISHING, dictation.phase)
        recognizer.phrases[0].onPhrase("fix it")
        assertEquals("fix it", draft)
        assertEquals(Dictation.Phase.IDLE, dictation.phase)
        assertEquals(1, recognizer.phrases.size)
    }

    @Test
    fun `nothing heard after cancelling reaches the draft`() {
        start()
        recognizer.phrases[0].onGuess("fix")
        dictation.cancel()
        draft = "typed instead"
        recognizer.phrases[0].onPhrase("fix it")
        recognizer.phrases[0].onEnd("late")
        assertEquals("typed instead", draft)
        assertEquals(1, recognizer.cancelled)
        assertEquals(emptyList<String>(), errors)
    }

    @Test
    fun `a failure ends it, keeps the words, and says why`() {
        start("Please")
        recognizer.phrases[0].onGuess("fix")
        recognizer.phrases[0].onEnd("no service")
        assertEquals(Dictation.Phase.IDLE, dictation.phase)
        assertEquals("Please fix", draft)
        assertEquals(listOf("no service"), errors)
    }

    @Test
    fun `falling silent is not a failure`() {
        assertNull(dictationFailure(SpeechRecognizer.ERROR_SPEECH_TIMEOUT))
        assertNull(dictationFailure(SpeechRecognizer.ERROR_NO_MATCH))
        assertNotNull(dictationFailure(SpeechRecognizer.ERROR_NETWORK))
    }
}
