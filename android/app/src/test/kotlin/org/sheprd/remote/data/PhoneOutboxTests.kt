package org.sheprd.remote.data

import kotlinx.serialization.encodeToString
import org.junit.Assert.*
import org.junit.Test
import org.sheprd.model.Cursor
import org.sheprd.model.PaneKey
import org.sheprd.model.SheprdJson

class PhoneOutboxTests {
    private fun message() = PhonePrompt(
        PaneKey("phone", "pane"), "pin", Cursor("epoch", 3),
        DeliveryTarget("epoch", "Agent", null, false), "same",
    )

    @Test fun restoreKeepsUncertainHeadAndIdenticalMessagesDistinct() {
        val first = message().copy(uncertain = true)
        val second = message()
        val rows = listOf(first, second)
        assertNotEquals(first.id, second.id)
        assertEquals(rows, SheprdJson.decodeFromString<List<PhonePrompt>>(SheprdJson.encodeToString(rows)))
    }

    @Test fun limitsApplyPerConversationAndAcrossComputers() {
        val item = SavedPrompt(message(), emptyList())
        val one = List(10) { item }
        assertTrue(one.withinLimits())
        assertFalse((one + item).withinLimits())
        val other = item.copy(message = item.message.copy(key = PaneKey("other", "pane")))
        assertTrue((one + other).withinLimits())
        assertTrue(item.copy(message = message().copy(created = 0)).expired)
        assertFalse(listOf(item.copy(pictures = listOf(ByteArray(3_500_001)))).withinLimits())
    }
}
