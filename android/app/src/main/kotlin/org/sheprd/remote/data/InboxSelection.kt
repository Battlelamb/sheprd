package org.sheprd.remote.data

import org.sheprd.model.ChatInbox
import org.sheprd.model.ChatItem
import org.sheprd.model.PaneKey

/** The reply that was visible when a chat was selected, including on older hosts. */
internal data class InboxSelection(
    val key: PaneKey,
    val workspace: String,
    val tab: String,
    val state: ChatInbox?,
    val lastReply: Long?,
) {
    /** A read expects an unread reply. Undo expects the opposite mark to the original action. */
    fun requireReadTarget(current: ChatItem?, read: Boolean) {
        check(current != null && !current.needsYou && current.selection == this && current.unread == read) {
            "Chat changed. Select it again."
        }
    }
}

internal val ChatItem.selection: InboxSelection
    get() = InboxSelection(key, workspace.id, chat.tab, chat.summary?.inbox, chat.summary?.lastTurnEndedMs)
