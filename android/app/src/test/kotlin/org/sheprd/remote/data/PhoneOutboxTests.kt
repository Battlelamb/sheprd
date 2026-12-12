package org.sheprd.remote.data

import kotlinx.serialization.encodeToString
import org.junit.Assert.*
import org.junit.Test
import org.sheprd.model.Cursor
import org.sheprd.model.PaneKey
import org.sheprd.model.SheprdJson
import org.sheprd.model.Transcript
import org.sheprd.model.TranscriptStatus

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

    @Test fun automaticDeliveryRequiresAnUnchangedIdleConversation() {
        val saved = SavedPrompt(message(), emptyList())
        val live = saved.message.cursor
        val chat = Transcript(agent = "Agent", status = TranscriptStatus.Idle, promptDelivery = true)
        assertTrue(saved.mayResume(chat, live, 5_000))
        assertFalse(saved.mayResume(chat, live, 30_001))
        assertFalse(saved.copy(message = message().copy(created = 0)).mayResume(chat, live, 5_000))
        assertFalse(saved.mayResume(chat, live.copy(seq = 4), 5_000))
        assertFalse(saved.mayResume(chat, live.copy(epoch = "new"), 5_000))
        assertFalse(saved.mayResume(chat.copy(agent = "Other"), live, 5_000))
        assertFalse(saved.mayResume(chat.copy(autoAccept = true), live, 5_000))
        assertFalse(saved.mayResume(chat.copy(promptDelivery = false), live, 5_000))
        assertFalse(saved.mayResume(chat.copy(status = TranscriptStatus.Working), live, 5_000))
        assertFalse(saved.copy(pictures = listOf(byteArrayOf(1))).mayResume(chat, live, 5_000))
        for (msg in listOf(message().copy(uncertain = true), message().copy(refusal = "full"), message().copy(text = "/reset"))) {
            assertFalse(saved.copy(message = msg).mayResume(chat, live, 5_000))
        }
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
