package org.sheprd.model

import kotlinx.serialization.encodeToString
import kotlinx.serialization.json.jsonObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Test

class WorktreeFilesTests {
    @Test fun rangesAreOneBasedInclusiveWithIndependentByteAndLineCaps() {
        val lines = listOf("alpha", "β", "", "last")
        assertEquals("β\n", WorktreeDocument.excerpt(lines, 2..3))
        assertNull(WorktreeDocument.excerpt(lines, 3..2))
        assertNull(WorktreeDocument.excerpt(lines, 0..2))
        assertNull(WorktreeDocument.excerpt(lines, 1..5))
        assertNull(WorktreeDocument.excerpt(List(101) { "" }, 1..101))
        assertNull(WorktreeDocument.excerpt(listOf("β".repeat(4097)), 1..1))
    }

    @Test fun requestCarriesRevisionAndFormatAndKeepsLocalDataOutOfReads() {
        val read = FileQuery("read", "topic", "checkout", "src/file.txt")
        assertFalse("text" in SheprdJson.parseToJsonElement(SheprdJson.encodeToString(read)).jsonObject)
        val save = read.copy(action = "save", revision = "before", text = "a\nb", crlf = true, bom = true)
        assertEquals(save, SheprdJson.decodeFromString<FileQuery>(SheprdJson.encodeToString(save)))
        val response = """{"checkout":"","entries":[],"more":false,"partial":false,"document":null,"error":"conflict"}"""
        assertEquals("conflict", SheprdJson.decodeFromString<FileAnswer>(response).error)
    }
}
