package org.sheprd.remote.data

import kotlinx.coroutines.test.runTest
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertSame
import org.junit.Assert.assertTrue
import org.junit.Rule
import org.junit.Test
import org.junit.rules.TemporaryFolder
import org.sheprd.model.AuthPrompt
import org.sheprd.model.AuthState
import org.sheprd.model.Change
import org.sheprd.model.ChatSnapshot
import org.sheprd.model.Cursor
import org.sheprd.model.CursorChange
import org.sheprd.model.Entry
import org.sheprd.model.EntryKind
import org.sheprd.model.PaneKey
import org.sheprd.model.ToolContent
import org.sheprd.model.Transcript
import org.sheprd.model.TranscriptStatus

class ChatCacheTests {
    @get:Rule val folder = TemporaryFolder()
    private val key = PaneKey("../computer", "core:/chat")
    private val transcript = Transcript(
        agent = "Codex",
        status = TranscriptStatus.Working,
        entries = listOf(
            Entry(1, EntryKind.User("What changed?")),
            Entry(2, EntryKind.ToolEntry("call", listOf(ToolContent.Diff("test", "old", "new")), title = "Edit")),
            Entry(3, EntryKind.Agent("Done")),
        ),
    )
    private val live = ChatViewState(key, transcript, Cursor("one", 3), connected = true)
    private val snapshot = ChatSnapshot(key.pane, live.cursor, true, transcript)

    @Test fun restoresDetailsBeforeWriteAndAfterRelaunchWithoutRestoringSignInOrConnection() = runTest {
        val cache = ChatCache(folder.root, this)
        val signIn = AuthPrompt("agent", "Agent", state = AuthState.InProgress("method", userCode = "once", instructions = ""))
        cache.save(live.copy(transcript = transcript.copy(auth = signIn)))
        assertEquals(snapshot.copy(connected = false, cursor = null), cache.peek(key))
        testScheduler.advanceUntilIdle()
        val relaunched = ChatCache(folder.root, this)
        assertEquals(cache.peek(key), relaunched.read(key))
        assertNull(relaunched.read(key.copy(device = "second")))
        assertFalse(folder.root.listFiles()!!.single().readText().contains("once"))
        cache.forget(key.device)
        testScheduler.advanceUntilIdle()
        assertNull(cache.peek(key))
        assertNull(relaunched.read(key))
    }

    @Test fun previewIsReadableButCannotAuthorizeSendOrSuppressFallback() {
        val preview = ChatViewState(key).withPreview(snapshot)
        assertTrue(preview.refreshing)
        assertFalse(preview.connected)
        assertEquals(transcript, preview.transcript)
        val fresh = preview.withSnapshot(snapshot.copy(transcript = Transcript(agent = "new")), preview.generation)
        assertTrue(fresh.connected)
        assertFalse(fresh.refreshing)
        assertEquals("new", fresh.transcript?.agent)
        assertSame(fresh, fresh.withPreview(snapshot))
        assertSame(fresh, fresh.withSnapshot(snapshot, preview.generation))
        assertTrue(fresh.disconnected().refreshing)
        assertFalse(fresh.disconnected().connected)
        assertFalse(preview.copy(problem = "Unavailable").refreshing)
        assertFalse(preview.withSnapshot(snapshot.copy(connected = false), preview.generation).refreshing)
    }

    @Test fun onlyCompleteMatchingPreviewsCanResumeWithoutRedownloading() {
        val disk = ChatViewState(key).withPreview(snapshot)
        assertNull(disk.resumeCursor)
        assertSame(disk, disk.resumed(checkNotNull(snapshot.cursor), true))
        val memory = ChatViewState(key).withPreview(snapshot, complete = true)
        assertSame(memory, memory.resumed(Cursor("another", 3), true))
        val resumed = memory.resumed(checkNotNull(snapshot.cursor), true)
        assertFalse(resumed.refreshing)
        assertTrue(resumed.connected)
        assertSame(resumed, resumed.withSnapshot(snapshot, fallbackFor = memory.generation))
    }

    @Test fun lateFallbackAfterDisconnectCannotRestoreAnOldConnection() {
        val pending = ChatViewState(key).withPreview(snapshot)
        val reconnect = pending.withSnapshot(snapshot).disconnected()
        assertSame(reconnect, reconnect.withSnapshot(snapshot, fallbackFor = pending.generation))
        assertFalse(reconnect.connected)
        assertTrue(reconnect.refreshing)
        assertTrue(reconnect.withSnapshot(snapshot).connected)
    }

    @Test fun gapsAndRejectedChangesPreserveLastCompletePreviewUntilResubscribed() {
        val edit = CursorChange(Cursor("one", 4), Change.Append(3, "!"))
        val valid = live.applyingCompleteBatch(listOf(edit))
        assertEquals("Done!", valid.transcript?.entries?.last()?.kind?.textValue)
        assertEquals(edit.cursor, valid.cursor)
        val gap = edit.copy(cursor = Cursor("one", 6))
        val rejected = CursorChange(Cursor("one", 5), Change.Append(999, "!"))
        for (invalid in listOf(gap, rejected)) {
            val result = live.applyingCompleteBatch(listOf(edit, invalid))
            assertTrue(result.refreshing)
            assertFalse(result.connected)
            assertEquals(live.cursor, result.cursor)
            assertEquals(live.transcript, result.transcript)
        }
    }

    @Test fun clearFencesPendingSavesAndDiskKeepsOnlyRecentTurns() = runTest {
        val cache = ChatCache(folder.root, this)
        cache.save(live)
        cache.clear()
        testScheduler.advanceUntilIdle()
        assertNull(cache.read(key))
        cache.save(live)
        val entries = (1L..220).map { Entry(it, EntryKind.Agent("response")) }
        cache.save(live.copy(transcript = transcript.copy(entries = entries)))
        testScheduler.advanceUntilIdle()
        val restored = checkNotNull(cache.read(key)).transcript
        assertTrue(restored.truncated)
        assertEquals(entries.takeLast(200), restored.entries)
        folder.root.listFiles()!!.single().writeText("corrupt")
        assertNull(cache.read(key))
    }
}
