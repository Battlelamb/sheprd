package org.sheprd.model

import org.junit.Assert.*
import org.junit.Test

class ComposerChoiceTest {
    @Test fun choicesRespectAgentAndDraft() {
        val rows = ComposerChoice.choices(
            listOf(SlashCommand("review"), SlashCommand("skill:pdf", "Documents"), SlashCommand("review"), SlashCommand("model")),
            listOf(TextShortcut("a", "Ship", "Commit it")), session = true, model = true,
        )
        assertEquals(listOf("/review", "pdf", "/model", "/status", "Ship"), rows.map { it.title })
        assertEquals("/review ", rows[0].applyingTo("/re"))
        assertTrue(rows[1].matches("PDF", inline = true))
        assertTrue(rows[1].matches("skill:pd", inline = true))
        assertFalse(rows[1].matches("s", inline = true))
        assertEquals("/tmp/notes", rows[3].applyingTo("/tmp/notes"))
        assertTrue(rows[1].matches("document", inline = false))
        assertEquals("/skill:pdf Read this", rows[1].applyingTo("Read this"))
        assertFalse(rows[2].opensSession)
        assertEquals("Keep", rows[3].applyingTo("Keep"))
        assertEquals("Commit it", rows[4].applyingTo("/sh"))
        assertEquals("Keep Commit it", rows[4].applyingTo("Keep"))
        assertEquals("", ComposerChoice.slashQuery("/"))
        assertNull(ComposerChoice.slashQuery("/review file"))
        assertNull(ComposerChoice.slashQuery("path/to"))
        assertTrue(ComposerChoice.choices(emptyList(), emptyList(), false, false).isEmpty())
    }
}
