package org.sheprd.remote.data

import android.app.Application
import java.io.File
import javax.crypto.KeyGenerator
import kotlinx.coroutines.runBlocking
import org.junit.Assert.assertArrayEquals
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Rule
import org.junit.Test
import org.junit.rules.TemporaryFolder
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import org.sheprd.model.Cursor
import org.sheprd.model.PaneKey

@RunWith(RobolectricTestRunner::class)
@Config(application = Application::class, sdk = [35])
class OutboxRecoveryTests {
    @get:Rule val folder = TemporaryFolder()
    private val key = KeyGenerator.getInstance("AES").generateKey()
    private var retired = false
    private fun disk() = OutboxDisk(folder.root, { key }) { retired = true }

    private fun row(device: String, slot: String, uncertain: Boolean = false) = SavedPrompt(
        PhonePrompt(
            PaneKey(device, "chat"), "pin", Cursor("epoch", 1), DeliveryTarget("epoch", "Agent", null, false),
            "Draft $slot", slot = slot, uncertain = uncertain,
        ),
        listOf(byteArrayOf(4, 5, 6)),
    )

    @Test fun privatePromptsPinSelectionAndRecheckTheQueue() = runBlocking {
        val pending = row("a", "1", uncertain = true)
        val box = PhoneOutbox(disk(), this)
        assertTrue(box.load())
        val chosen = PromptDestination(pending.message.key, "pin", "w", "original")
        assertEquals("original", chosen.checkedEpoch(box) { chosen })
        assertTrue(runCatching { chosen.checkedEpoch(box) { chosen.copy(epoch = "replacement") } }.isFailure)
        val legacy = chosen.copy(epoch = null)
        assertTrue(runCatching { legacy.checkedEpoch(box) { legacy } }.isFailure)
        assertTrue(box.enqueue(pending))
        assertTrue(runCatching { chosen.checkedEpoch(box) { chosen } }.isFailure)
    }

    @Test fun contextCannotOvertakeRestoredMessagesInTheSameChat() = runBlocking {
        val pending = row("a", "1", uncertain = true)
        disk().save(emptyList(), listOf(pending))
        val box = PhoneOutbox(disk(), this)
        assertFalse(box.canSendContext(pending.message.key, "pin"))
        assertTrue(box.load())
        assertFalse(box.canSendContext(pending.message.key, "pin"))
        assertTrue(box.canSendContext(PaneKey("a", "other"), "pin"))
    }

    @Test fun corruptRecordDoesNotBlockOtherChatsOrGetSilentlyDiscarded() = runBlocking {
        val healthy = row("a", "1")
        disk().save(emptyList(), listOf(healthy, row("b", "2", uncertain = true)))
        val bad = File(folder.root, "2.msg")
        val bytes = bad.readBytes()
        bytes[bytes.lastIndex] = (bytes.last().toInt() xor 1).toByte()
        bad.writeBytes(bytes)
        val box = PhoneOutbox(disk(), this)
        assertTrue(box.load())
        assertEquals(setOf(bad), box.unreadable.value)
        assertEquals(healthy.message, box.rows.value.single().message)
        assertTrue(box.edit(healthy.copy(message = healthy.message.copy(text = "Edited"))))
        assertEquals("Edited", box.rows.value.single().message.text)
        box.forget("a")
        assertTrue(box.load())
        assertTrue(box.rows.value.isEmpty())
        assertFalse(retired)
        assertArrayEquals(bytes, bad.readBytes())
        val fresh = row("c", "")
        assertTrue(box.enqueue(fresh))
        assertTrue(box.recover())
        assertTrue(bad.exists())
        assertTrue(box.recover(box.unreadable.value))
        assertFalse(bad.exists())
        assertTrue(box.unreadable.value.isEmpty())
        assertFalse(retired)
        val restored = disk().read().first.single()
        assertEquals(fresh.id, restored.id)
        assertArrayEquals(fresh.pictures.single(), restored.pictures.single())
    }

    @Test fun discardRechecksTheConfirmedFilesAndRetainsRecoveredUncertainHeads() = runBlocking {
        val pending = row("a", "1", uncertain = true)
        disk().save(emptyList(), listOf(pending))
        val first = File(folder.root, "1.msg")
        val original = first.readBytes()
        first.writeBytes(byteArrayOf(1))
        val box = PhoneOutbox(disk(), this)
        assertTrue(box.load())
        val confirmed = box.unreadable.value
        assertEquals(setOf(first), confirmed)
        first.writeBytes(original)
        val other = File(folder.root, "2.msg").apply { writeBytes(original) }
        assertTrue(box.recover(confirmed))
        assertEquals(pending.message, box.rows.value.single().message)
        assertEquals(setOf(other), box.unreadable.value)
        assertTrue(first.exists() && other.exists())
        assertFalse(box.edit(pending))
        assertFalse(retired)
    }
}
