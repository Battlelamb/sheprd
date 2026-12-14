package org.sheprd.remote.net

import kotlinx.serialization.json.Json
import org.junit.Assert.*
import org.junit.Test

class McpTest {
    @Test fun pasteDiscardsHeadersAndEnvironmentBeforeEncoding() {
        val draft = McpDraft.parse("""{"mcpServers":{"demo":{"url":"https://example.org/mcp","headers":{"X-Key":"discard"},"env":{"A":"discard"}}}}""")
        assertTrue(draft.redacted)
        assertFalse(draft.validated().toString().contains("discard"))
        assertTrue(runCatching { draft.copy(auth = "header", header = "X-Key: value").validated() }.isFailure)
        assertTrue(runCatching { McpDraft("demo", "/bin/stub", true, variables = "KEY=value").validated() }.isFailure)
        assertTrue(runCatching { McpDraft.parse("""{"mcp_servers":{"demo":{"url":"https://example.org/?key=value"}}}""") }.isFailure)
        assertTrue(runCatching { McpDraft.parse("""{"mcpServers":{"demo":{"command":"test","args":["--token","value"]}}}""") }.isFailure)
    }

    @Test fun inventoryIsBoundToRevisionAgentAndFolder() {
        val row = McpServer("a", "s", true, true, false, null, revision = "now", auth = "none",
            agents = listOf("codex"), policy = McpPolicy(mapOf("one" to true), false, true))
        val data = McpOverview(1, true, false, "sync", emptyList(), mapOf("one" to "Project"),
            mapOf("codex" to "Codex"), listOf("pi"), emptyList(), listOf(row), listOf(
                McpInventory("old", null, "", listOf("old"), false),
                McpInventory("now", "one", "codex", listOf("s__list"), false),
            ))
        assertEquals(listOf("s__list"), data.tools(row, "codex", "one"))
        assertTrue(data.tools(row, "codex", "two").isEmpty())
        assertTrue(data.tools(row, "claude", "one").isEmpty())
        assertTrue(data.copy(online = false).tools(row, "codex", "one").isEmpty())
    }

    @Test fun legacyVersionRemainsOpaque() {
        val row = Json.decodeFromString<McpServer>("""{"id":"a","name":"s","approved":true,"enabled":true,"shared":false,"authentication":false,"signed":false,"version":"18446744073709551615"}""")
        assertFalse(row.attention)
        assertEquals("18446744073709551615", row.version)
    }
}
