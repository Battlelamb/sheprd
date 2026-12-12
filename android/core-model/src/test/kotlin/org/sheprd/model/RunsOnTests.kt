package org.sheprd.model

import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Test

class RunsOnTests {
    private fun row(backend: String?): Home.ChatRow {
        val field = backend?.let { ""","backend":"$it"""" }.orEmpty()
        return SheprdJson.decodeFromString(Home.ChatRow.serializer(), """{"pane":"p1","tab":"t1","title":"Chat"$field}""")
    }

    private fun transcript(service: String?): Transcript {
        val field = service?.let { ""","service":"$it"""" }.orEmpty()
        return SheprdJson.decodeFromString(Transcript.serializer(), """{"agent":"claude"$field}""")
    }

    @Test
    fun backendsGoByTheDesktopsNames() {
        assertEquals("Herdr 1", row("herdr").backendName)
        assertEquals("Herdr 2", row("herdr-core").backendName)
        assertEquals("tmux", row("tmux").backendName)
        assertEquals("zellij", row("zellij").backendName)
        assertNull(row(null).backendName)
    }

    @Test
    fun aChatRunsOnItsServiceOnItsBackend() {
        assertEquals("T3 Code on Herdr 2", transcript("t3_code").runsOn("Herdr 2"))
        assertEquals("T3 Code", transcript("t3_code").runsOn(null))
        assertEquals("Herdr 1", transcript(null).runsOn("Herdr 1"))
        assertEquals("Herdr 1", transcript("someday").runsOn("Herdr 1"))
        assertNull(transcript(null).runsOn(null))
    }
}
