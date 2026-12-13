package org.sheprd.remote.ui.chat

import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.rounded.Schedule
import androidx.compose.material3.*
import androidx.compose.runtime.*
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import org.sheprd.model.ChatInbox
import org.sheprd.model.ChatItem
import org.sheprd.model.InboxFolder
import org.sheprd.remote.data.FleetController
import org.sheprd.remote.data.MachineLinkState
import org.sheprd.remote.ui.design.BannerCard
import org.sheprd.remote.ui.home.inboxDate
import org.sheprd.remote.ui.settings.ProvidersUsagePage

@OptIn(ExperimentalMaterial3Api::class)
@Composable
internal fun InboxRecovery(fleet: FleetController, chat: ChatItem) {
    val state = chat.chat.summary?.inbox ?: return
    if (!state.limited && state.folder == InboxFolder.ACTIVE) return
    val scope = rememberCoroutineScope()
    var pending by remember(state.session) { mutableStateOf(false) }
    var error by remember(state.session, state.revision) { mutableStateOf<String?>(null) }
    var confirm by remember(state.session, state.revision) { mutableStateOf<ChatInbox?>(null) }
    var limits by remember { mutableStateOf(false) }
    val host = chat.computer.name
    val at = state.resetMs
    var future by remember(at) { mutableStateOf(at != null && at > System.currentTimeMillis()) }
    LaunchedEffect(at) {
        if (at != null) {
            delay((at - System.currentTimeMillis()).coerceAtLeast(0))
            future = false
        }
    }

    fun submit(action: String, snapshot: ChatInbox = state) {
        if (pending) return
        pending = true
        error = null
        scope.launch {
            try {
                check(fleet.state.value.machines.any { it.computer.device == chat.key.device && it.status == MachineLinkState.ONLINE }) { "$host is offline." }
                val (client, bearer) = fleet.sessionFor(chat.key.device)
                client.editInbox(chat.key.pane, snapshot.edit(action), bearer)
            } catch (e: CancellationException) {
                throw e
            } catch (e: Exception) {
                val warning = if (action == "cancel") "Cancellation unconfirmed. The attempt may still run. " else ""
                error = warning + (e.message ?: "Review this chat before retrying.")
            } finally {
                pending = false
            }
        }
    }
    val deferred = state.folder != InboxFolder.ACTIVE
    val title = when {
        state.scheduled -> "Resume scheduled"
        deferred -> state.folder.title
        state.expired -> "Resume skipped"
        state.changed -> "Reset time changed"
        else -> "Usage limit reached"
    }
    val detail = when {
        state.settled -> "Reopen to return to Home."
        state.untilMs != null -> "Back " + state.untilMs?.let(::inboxDate)
        at != null -> "$host · " + inboxDate(at)
        else -> "Reset time unknown. Retry manually."
    }
    val primary = when {
        state.scheduled -> "Cancel resume"
        deferred -> if (state.settled) "Reopen" else "Wake"
        at == null || state.attempted -> "Check usage"
        future -> "Resume at reset"
        else -> "Resume now"
    }
    val offer = !pending && !state.scheduled && !deferred && future
    BannerCard(
        Icons.Rounded.Schedule, MaterialTheme.colorScheme.primary, title,
        if (pending) "Waiting for $host…" else listOfNotNull(detail, error).joinToString("\n"),
        actionLabel = primary.takeUnless { pending },
        onAction = {
            when {
                state.scheduled -> submit("cancel")
                deferred -> submit("wake")
                at == null || state.attempted -> limits = true
                future -> confirm = state
                else -> submit("resume_now")
            }
        },
        secondaryActionLabel = "Snooze until reset".takeIf { offer },
        onSecondaryAction = { submit("until_reset") },
    )
    confirm?.let { snapshot ->
        AlertDialog(
            onDismissRequest = { confirm = null }, title = { Text("Continue once on $host?") },
            text = { Text("At " + snapshot.resetMs?.let(::inboxDate) + ", $host will ask this agent to continue the interrupted task once, even if this phone is offline. New input received there cancels it.") },
            confirmButton = { TextButton(onClick = { confirm = null; submit("resume", snapshot) }) { Text("Resume at reset") } },
            dismissButton = { TextButton(onClick = { confirm = null }) { Text("Cancel") } },
        )
    }
    if (limits) ModalBottomSheet(onDismissRequest = { limits = false }) { ProvidersUsagePage(fleet) }
}
