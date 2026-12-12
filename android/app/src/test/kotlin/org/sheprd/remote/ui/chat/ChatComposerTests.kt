package org.sheprd.remote.ui.chat

import java.io.File
import org.junit.Assert.assertArrayEquals
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test
import org.sheprd.remote.ui.design.ComposerAction

class ChatComposerTests {
    @Test
    fun `stop shows only while the agent answers and nothing is drafted`() {
        assertEquals(ComposerAction.STOP, composerAction(answering = true, empty = true))
        assertEquals(ComposerAction.DICTATE, composerAction(answering = false, empty = true))
        assertEquals(ComposerAction.SEND, composerAction(answering = false, empty = false))
    }

    @Test
    fun `a draft or picture waiting keeps send available while the agent answers`() {
        assertEquals(ComposerAction.SEND, composerAction(answering = true, empty = false))
    }

    @Test
    fun `dictation keeps the button until its words settle`() {
        assertEquals(ComposerAction.STOP_DICTATING, composerAction(answering = true, empty = false, Dictation.Phase.LISTENING))
        assertEquals(ComposerAction.FINISH_DICTATING, composerAction(answering = false, empty = true, Dictation.Phase.FINISHING))
    }

    @Test
    fun `added pictures join those already waiting, up to what a message takes`() {
        assertEquals(listOf("a", "b"), withPictures(listOf("a"), listOf("a", "b")))
        assertEquals(listOf("a", "b", "c", "d"), withPictures(listOf("a", "b", "c"), listOf("d", "e")))
    }

    @Test
    fun `a copied picture is kept whole or not at all`() {
        val file = File.createTempFile("pasted", null)
        try {
            assertTrue(copyBounded(ByteArray(10) { 7 }.inputStream(), file, limit = 10))
            assertArrayEquals(ByteArray(10) { 7 }, file.readBytes())
            assertFalse(copyBounded(ByteArray(11).inputStream(), file, limit = 10))
            assertFalse(file.exists())
        } finally {
            file.delete()
        }
    }
}
