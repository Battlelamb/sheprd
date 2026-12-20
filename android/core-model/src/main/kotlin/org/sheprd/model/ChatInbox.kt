package org.sheprd.model

import kotlinx.serialization.SerialName
import kotlinx.serialization.Serializable

@Serializable
data class ChatInbox(
    val session: String,
    val revision: Long,
    val settled: Boolean,
    val limited: Boolean,
    val scheduled: Boolean,
    val changed: Boolean,
    val attempted: Boolean,
    val expired: Boolean,
    @SerialName("until_ms") val untilMs: Long? = null,
    @SerialName("push_enabled") val pushEnabled: Boolean? = null,
    @SerialName("reset_ms") val resetMs: Long? = null,
) {
    val folder: InboxFolder get() = when {
        settled -> InboxFolder.SETTLED
        untilMs != null -> InboxFolder.SNOOZED
        else -> InboxFolder.ACTIVE
    }

    fun edit(action: String, until: Long? = resetMs) = Edit(session, revision, action, until)

    @Serializable
    data class Edit(
        val session: String,
        val revision: Long,
        val action: String,
        @SerialName("until_ms") val untilMs: Long?,
    )
}

enum class InboxFolder(val title: String) {
    ACTIVE("Select chats"), SNOOZED("Snoozed"), SETTLED("Settled")
}

val ChatItem.inboxFolder: InboxFolder get() =
    if (needsYou) InboxFolder.ACTIVE else chat.summary?.inbox?.folder ?: InboxFolder.ACTIVE

enum class InboxAction(val wire: String) {
    MUTE_PUSH("mute_push"), UNMUTE_PUSH("unmute_push"),
    SNOOZE("snooze"), SETTLE("settle"), WAKE("wake"), UNDO("undo"),
    READ("read"), UNREAD("unread"), FAVORITE("favorite"), UNFAVORITE("unfavorite")
}

fun ChatItem.allowsInbox(action: InboxAction): Boolean {
    val summary = chat.summary
    val state = summary?.inbox
    return when (action) {
        InboxAction.MUTE_PUSH -> state?.pushEnabled == true
        InboxAction.UNMUTE_PUSH -> state?.pushEnabled == false
        InboxAction.READ -> unread
        InboxAction.UNREAD -> !unread
        InboxAction.FAVORITE -> !favorite
        InboxAction.UNFAVORITE -> favorite
        InboxAction.WAKE -> inboxFolder != InboxFolder.ACTIVE
        InboxAction.UNDO -> state != null
        else -> state != null && !needsYou && !state.scheduled && inboxFolder == InboxFolder.ACTIVE &&
            (summary.standing == Home.Standing.IDLE || summary.standing == Home.Standing.WORKING) &&
            (action == InboxAction.SNOOZE || (!working && summary.running == 0 && !state.limited))
    }
}
