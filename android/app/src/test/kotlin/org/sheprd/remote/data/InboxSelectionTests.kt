package org.sheprd.remote.data

import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.runBlocking
import org.junit.Assert.assertFalse
import org.junit.Assert.assertThrows
import org.junit.Test
import org.sheprd.model.ChatItem
import org.sheprd.model.DemoData
import org.sheprd.model.Home

class InboxSelectionTests {
    private val item = ChatItem(
        DemoData.studio, Home.Workspace(id = "w", label = "studio", cwd = "/demo"),
        Home.ChatRow(pane = "p", tab = "t", title = "Tests", status = Home.AgentStatus.IDLE,
            unread = true, summary = Home.Summary(lastTurnEndedMs = 1L)),
    )

    @Test fun queuedReadAndUndoCannotHideAnotherReply() = runBlocking {
        val requests = OrderedRequests(this)
        val hold = CompletableDeferred<Unit>()
        requests.launch(item.key.device) { hold.await() }
        var current = item
        val selected = item.selection
        var sent = false
        val job = requests.launch(item.key.device) {
            runCatching {
                selected.requireReadTarget(current, read = true)
                sent = true
            }
        }
        current = item.copy(chat = item.chat.copy(summary = Home.Summary(lastTurnEndedMs = 2L)))
        hold.complete(Unit)
        job.join()
        assertFalse(sent)
    }

    @Test fun sameReplyMustStillNeedTheExpectedMark() {
        val read = item.copy(chat = item.chat.copy(unread = false))
        item.selection.requireReadTarget(item, read = true)
        item.selection.requireReadTarget(read, read = false)
        for (changed in listOf(null, read, item.copy(chat = item.chat.copy(tab = "other")),
            item.copy(chat = item.chat.copy(status = Home.AgentStatus.BLOCKED)))) {
            assertThrows(IllegalStateException::class.java) {
                item.selection.requireReadTarget(changed, read = true)
            }
        }
    }
}
