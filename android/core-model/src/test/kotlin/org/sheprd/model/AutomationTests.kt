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
}
