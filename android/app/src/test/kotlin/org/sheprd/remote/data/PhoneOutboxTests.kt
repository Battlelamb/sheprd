package org.sheprd.remote.data

import kotlinx.serialization.encodeToString
import kotlinx.serialization.json.encodeToJsonElement
import kotlinx.serialization.json.jsonObject
import kotlinx.serialization.json.jsonPrimitive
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

    @Test fun freshMessagesAlwaysPersistTheirOriginalAgeAndIdentity() {
        val prompt = message()
        val record = SheprdJson.encodeToJsonElement(prompt).jsonObject
        assertEquals(prompt.created.toString(), record.getValue("created").jsonPrimitive.content)
        assertEquals(prompt.id, record.getValue("id").jsonPrimitive.content)
    }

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

    @Test fun editRetainsSlotAndProtectsUncertainAttempts() {
        val original = SavedPrompt(message().copy(slot = "first"), listOf(byteArrayOf(1)))
        val updated = original.revised("edited", listOf(byteArrayOf(2)))
        assertEquals("first", updated.message.slot)
        assertNotEquals(original.id, updated.id)
        assertEquals("same", original.message.text)
        assertArrayEquals(byteArrayOf(1), original.pictures.single())
        assertArrayEquals(byteArrayOf(2), updated.pictures.single())
        val locked = original.copy(message = original.message.copy(uncertain = true))
        assertSame(locked, locked.revised("changed", emptyList()))
    }

    @Test fun capabilitiesDefaultOffAndCommandsNameUploadsOnly() {
        val old = SheprdJson.decodeFromString<org.sheprd.model.Queued>("""{"id":"a","text":"hello"}""")
        assertNull(old.editToken)
        val asked = SheprdJson.decodeFromString<org.sheprd.model.AskedQuestion>("""{"text":"which?"}""")
        assertNull(asked.fileToken)
        val edit = org.sheprd.model.ChatCommand.EditQueued("a", "r", "test", listOf(1), listOf("img"))
        assertEquals("""{"command":"edit_queued","id":"a","edit_token":"r","text":"test","keep":[1],"attachments":[{"path":"img"}]}""", edit.toJsonObject().toString())
        val answer = org.sheprd.model.ChatCommand.AnswerWithFile(5, "q", "", "doc")
        assertEquals("""{"command":"answer_with_file","permission":5,"file_token":"q","text":"","attachment":{"path":"doc"}}""", answer.toJsonObject().toString())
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
