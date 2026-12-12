package org.sheprd.remote.data

import org.junit.Assert.assertEquals
import org.junit.Assert.assertThrows
import org.junit.Assert.assertTrue
import org.junit.Test
import org.sheprd.model.Created

class WorktreeShareTests {
    @Test
    fun remembersCreationEvenWhenTheFirstPromptWasNotDelivered() {
        var saved = 0
        val failure = assertThrows(IllegalStateException::class.java) {
            finishWorktreeShare(Created(prompted = false), expectsPrompt = true) { saved++ }
        }
        assertEquals(1, saved)
        assertTrue(failure.message.orEmpty().contains("did not receive"))
    }

    @Test
    fun remembersSuccessfulSharesWithAndWithoutAPromptOnceEach() {
        var saved = 0
        finishWorktreeShare(Created(prompted = true), expectsPrompt = true) { saved++ }
        finishWorktreeShare(Created(prompted = false), expectsPrompt = false) { saved++ }
        assertEquals(2, saved)
    }
}
