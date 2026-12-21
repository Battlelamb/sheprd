package org.sheprd.terminal

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class TermCompositionTests {
    @Test
    fun composingStaysLocalUntilCommitted() {
        val composition = TermComposition()
        composition.compose("n")
        composition.compose("ni")
        assertEquals("ni", composition.marked)
        assertEquals("你", composition.commit("你"))
        assertEquals("", composition.marked)
    }

    @Test
    fun finishingCommitsWhatIsComposing() {
        val composition = TermComposition()
        composition.compose("かな")
        assertEquals("かな", composition.finish())
        assertNull(composition.finish())
    }

    @Test
    fun backspaceEditsTheCompositionBeforeReachingThePane() {
        val composition = TermComposition()
        composition.compose("한글")
        assertFalse(composition.deleteBackward())
        assertEquals("한", composition.marked)
        assertFalse(composition.deleteBackward())
        assertEquals("", composition.marked)
        assertTrue(composition.deleteBackward())
    }

    @Test
    fun dictationPastesWhatWasHeardTrimmed() {
        assertEquals("git status", TermDictation.pasted("  git status \n"))
        assertNull(TermDictation.pasted("   "))
    }
}
