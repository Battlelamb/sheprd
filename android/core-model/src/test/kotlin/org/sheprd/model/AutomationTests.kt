package org.sheprd.model

import java.io.File
import kotlinx.serialization.json.jsonObject
import kotlinx.serialization.json.jsonPrimitive
import org.junit.Assert.*
import org.junit.Test

class AutomationTests {
    @Test
    fun scopeAndOutcomeAreIndependentOfApproval() {
        val path = "ios/SheprdRemoteCore/Tests/SheprdRemoteCoreTests/Fixtures/v2/automations.json"
        val json = listOf(File("../../$path"), File("../$path"), File(path)).first { it.exists() }.readText()
        val inventory = SheprdJson.decodeFromString<AutomationInventory>(json)
        val script = inventory.scripts.first()
        assertEquals(listOf("one"), inventory.spaces(script).map { it.id })
        assertEquals("stopped", script.status)
        assertEquals(1830175200L, script.next)
        assertNull(script.tokens)
        assertFalse(script.canRun)
        assertFalse(inventory.scripts[1].triggers[0].supported)
        assertEquals("needs approval", inventory.scripts[1].status)
        assertFalse(inventory.scripts[2].canRun)
        val request = SheprdJson.parseToJsonElement(automationIntent("run", script, 0, "one")).jsonObject
        assertNotNull(request["id"])
        assertEquals("one", request["request"]!!.jsonObject["target"]!!.jsonPrimitive.content)
        assertNull(request["request"]!!.jsonObject["run"])
    }

    @Test
    fun watchRequiresTheExactChatAndSerializesEveryEvent() {
        val chat = AutomationConversation("1234567890abcdef99", "p2", "codex", "Sync")
        val space = AutomationTarget("one", "s1", "/repo", "Fix", "/repo/wt", "feature", listOf(chat))
        val inventory = AutomationInventory(emptyList(), listOf(space), listOf("/repo"), true, false, 0, 1000, 1)
        val watch = AutomationWatch("lumen/desktop", 482, true, false, true, true)
        assertNull(inventory.watchDraft("p3", watch))
        assertNull(inventory.copy(targets = listOf(space, space)).watchDraft("p2", watch))
        assertNull(space.copy(branch = null).destination())
        val draft = requireNotNull(inventory.watchDraft("p2", watch))
        assertEquals("watch-1234567890abcdef-482", draft.name)
        assertEquals(space.destination(chat.id, watch), draft.binding)
        assertNull(space.destination()?.chat)
        val body = SheprdJson.parseToJsonElement(automationIntent("check", draft = draft)).jsonObject
        val wire = body.getValue("request").jsonObject.getValue("draft").jsonObject.getValue("binding").jsonObject.getValue("watch").jsonObject
        assertEquals("true", wire.getValue("merged").jsonPrimitive.content)
        assertEquals("false", wire.getValue("reviews").jsonPrimitive.content)
    }

    @Test
    fun queuedRunWaitsForNewManualHistoryAndThenStopsPolling() {
        val previous = AutomationRun(42, 1, "completed", "manual")
        val scheduled = AutomationRun(43, 2, "running", "schedule")
        val pending = requireNotNull(PendingAutomationRun(42).afterRefresh(listOf(previous, scheduled)))
        assertTrue(pending.waiting)
        assertNull(pending.afterRefresh(listOf(previous.copy(id = 44))))
        var unresolved = pending
        repeat(10) { unresolved = requireNotNull(unresolved.afterRefresh(emptyList())) }
        assertFalse(unresolved.waiting)
    }
}
