package org.sheprd.model

import org.junit.Assert.*
import org.junit.Test

class ChatInboxTests {
    private val state = SheprdJson.decodeFromString(ChatInbox.serializer(),
        """{"session":"AE4B395B-998D-4207-9210-AEB124EA049B","revision":9,"settled":false,"limited":true,"scheduled":false,"changed":false,"attempted":false,"expired":false,"reset_ms":1234567890000}""")

    @Test fun deadlineAndIdentityFollowEdit() {
        val edit = state.edit("until_reset")
        assertEquals(state.session, edit.session)
        assertEquals(9L, edit.revision)
        assertEquals(1234567890000L, edit.untilMs)
        assertEquals(InboxFolder.SNOOZED, state.copy(untilMs = 123L).folder)
    }

    @Test fun attentionWinsAndOldHostsKeepReadActions() {
        val item = ChatItem(DemoData.studio, Home.Workspace(id = "w", label = "studio", cwd = "/demo"),
            Home.ChatRow(pane = "p", tab = "t", title = "Tests", status = Home.AgentStatus.BLOCKED,
                summary = Home.Summary(inbox = state.copy(settled = true))))
        assertEquals(InboxFolder.ACTIVE, item.inboxFolder)
        assertFalse(item.allowsInbox(InboxAction.SETTLE))
        val old = item.copy(chat = item.chat.copy(status = Home.AgentStatus.IDLE, summary = null))
        assertTrue(old.allowsInbox(InboxAction.UNREAD))
        assertFalse(old.allowsInbox(InboxAction.SNOOZE))
        assertFalse(item.allowsInbox(InboxAction.MUTE_PUSH))
        val muted = old.copy(chat = old.chat.copy(summary = Home.Summary(inbox = state.copy(pushEnabled = false))))
        assertTrue(muted.allowsInbox(InboxAction.UNMUTE_PUSH))
        assertFalse(muted.allowsInbox(InboxAction.MUTE_PUSH))
        assertEquals("unmute_push", state.edit(InboxAction.UNMUTE_PUSH.wire).action)
    }
}
