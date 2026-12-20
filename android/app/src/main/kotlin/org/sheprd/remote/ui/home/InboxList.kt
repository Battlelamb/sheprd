package org.sheprd.remote.ui.home

import android.app.DatePickerDialog
import android.app.TimePickerDialog
import android.text.format.DateFormat
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.rounded.Check
import androidx.compose.material.icons.rounded.Warning
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.launch
import org.sheprd.model.AgentSort
import org.sheprd.model.ChatInbox
import org.sheprd.model.ChatItem
import org.sheprd.model.HomeRow
import org.sheprd.model.InboxAction
import org.sheprd.model.InboxFolder
import org.sheprd.model.PaneKey
import org.sheprd.model.allowsInbox
import org.sheprd.remote.data.FleetController
import org.sheprd.remote.data.MachineLinkState
import org.sheprd.remote.data.selection
import org.sheprd.remote.ui.design.*
import java.time.Instant
import java.time.ZoneId
import java.time.ZonedDateTime
import java.time.format.DateTimeFormatter

internal data class InboxRequest(val folder: InboxFolder, val first: PaneKey? = null)

private data class Job(val item: ChatItem, val action: InboxAction, val edit: ChatInbox.Edit? = null, val reversing: Boolean = false)

internal fun inboxDate(ms: Long): String = Instant.ofEpochMilli(ms).atZone(ZoneId.systemDefault())
    .format(DateTimeFormatter.ofPattern("MMM d, HH:mm z"))

private suspend fun FleetController.applyInbox(job: Job): Job? {
    val key = job.item.key
    val current = state.value.chatItems.firstOrNull { it.key == key } ?: error("Chat closed")
    check(current.chat.summary?.inbox?.session == job.item.chat.summary?.inbox?.session) { "Session changed" }
    if (job.action in listOf(InboxAction.READ, InboxAction.UNREAD, InboxAction.FAVORITE, InboxAction.UNFAVORITE)) {
        check(!current.needsYou && current.selection == job.item.selection && current.allowsInbox(job.action)) { "Chat changed. Select it again." }
    }
    check(state.value.machines.any { it.computer.device == key.device && it.status == MachineLinkState.ONLINE }) { "Offline" }
    when (job.action) {
        InboxAction.READ, InboxAction.UNREAD -> {
            val read = job.action == InboxAction.READ
            updateInboxRead(job.item.selection, read)
            if (!job.reversing) return Job(job.item, if (read) InboxAction.UNREAD else InboxAction.READ, reversing = true)
        }
        InboxAction.FAVORITE, InboxAction.UNFAVORITE -> {
            val favorite = job.action == InboxAction.FAVORITE
            updateInboxFavorite(key, favorite)
            if (!job.reversing) return Job(job.item, if (favorite) InboxAction.UNFAVORITE else InboxAction.FAVORITE, reversing = true)
        }
        else -> {
            val (client, token) = sessionFor(key.device)
            val edit = checkNotNull(job.edit)
            val result = client.editInbox(key.pane, edit, token)
            if (job.action != InboxAction.UNDO && result.session == edit.session && result.revision == edit.revision + 1) {
                val inverse = when (job.action) {
                    InboxAction.MUTE_PUSH -> InboxAction.UNMUTE_PUSH
                    InboxAction.UNMUTE_PUSH -> InboxAction.MUTE_PUSH
                    else -> InboxAction.UNDO
                }
                return Job(job.item, InboxAction.UNDO, result.edit(inverse.wire))
            }
        }
    }
    return null
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
internal fun InboxList(
    fleet: FleetController, request: InboxRequest, groups: List<AgentSort.Section>,
    open: (PaneKey, String) -> Unit, dismiss: () -> Unit,
) {
    val scope = rememberCoroutineScope()
    val list = androidx.compose.foundation.lazy.rememberLazyListState()
    var progress by remember { mutableStateOf<String?>(null) }
    var outcome by remember { mutableStateOf<String?>(null) }
    var failures by remember { mutableStateOf(listOf<Pair<Job, String>>()) }
    var undo by remember { mutableStateOf(listOf<Job>()) }
    var picking by remember { mutableStateOf(false) }
    val chats = groups.flatMap { it.items }.filterIsInstance<HomeRow.Chat>().map { it.item }.filterNot { it.needsYou }
    var selected by remember(request) {
        mutableStateOf(setOfNotNull(chats.firstOrNull { it.key == request.first }?.selection))
    }
    val chosen = chats.filter { it.selection in selected }
    fun runJobs(jobs: List<Job>, retry: Boolean = false) {
        if (progress != null) return
        progress = "Updating " + jobs.size + " chats"
        failures = emptyList()
        if (!retry) undo = emptyList()
        scope.launch {
            try {
                jobs.forEachIndexed { index, job ->
                    val name = job.item.computer.name
                    progress = "$name · " + (index + 1) + " of " + jobs.size
                    try {
                        fleet.applyInbox(job)?.let { undo = undo + it }
                        selected = selected.filterNot { it.key == job.item.key }.toSet()
                    } catch (e: CancellationException) {
                        throw e
                    } catch (e: Exception) {
                        failures = failures + (job to ("$name · " + job.item.chat.title + " — " + (e.message ?: "Unconfirmed")))
                    }
                }
                if (failures.isNotEmpty()) list.scrollToItem(0)
                outcome = if (jobs.isEmpty()) "No eligible chats" else (jobs.size - failures.size).toString() + " of " + jobs.size + " updated"
            } finally {
                progress = null
            }
        }
    }
    fun submit(action: InboxAction, until: Long? = null) {
        runJobs(chosen.filter { it.allowsInbox(action) }.map { Job(it, action, it.chat.summary?.inbox?.edit(action.wire, until)) })
    }
    ModalBottomSheet(
        onDismissRequest = { if (progress == null) dismiss() },
        sheetState = rememberModalBottomSheetState(skipPartiallyExpanded = true, confirmValueChange = { progress == null }),
    ) {
        Column(Modifier.fillMaxHeight(.94f).padding(horizontal = Tokens.Space.xl), verticalArrangement = Arrangement.spacedBy(Tokens.Space.m)) {
            Row(verticalAlignment = Alignment.CenterVertically) {
                Text(if (chosen.isEmpty()) request.folder.title else chosen.size.toString() + " selected",
                    Modifier.weight(1f), style = MaterialTheme.typography.titleMedium)
                val all = chosen.isNotEmpty() && chosen.size == chats.size
                TextButton(onClick = { selected = if (all) emptySet() else chats.map { it.selection }.toSet() }, enabled = progress == null) {
                    Text(if (all) "Deselect" else "Select visible")
                }
                TextButton(onClick = dismiss, enabled = progress == null) { Text("Done") }
            }
            LazyColumn(Modifier.weight(1f), state = list, verticalArrangement = Arrangement.spacedBy(Tokens.Space.xs)) {
                if (failures.isNotEmpty()) {
                    items(failures) { Text(it.second, color = MaterialTheme.colorScheme.error) }
                    item { TextButton(onClick = { runJobs(failures.map { it.first }, true) }) { Text("Retry failed only") } }
                }
                if (chats.isEmpty()) item { Text("No selectable chats") }
                groups.forEach { group ->
                    val rows = group.items.filterIsInstance<HomeRow.Chat>()
                    if (rows.isNotEmpty()) item { Text(group.title, style = MaterialTheme.typography.titleSmall) }
                    items(rows, key = { it.item.id }) { row ->
                        val chat = row.item
                        val checked = !chat.needsYou && chat.selection in selected
                        fun toggle() {
                            if (progress != null) return
                            if (chat.needsYou) {
                                dismiss()
                                open(chat.key, chat.chat.title)
                            } else selected = if (checked) selected - chat.selection else selected + chat.selection
                        }
                        Row(verticalAlignment = Alignment.CenterVertically) {
                            Column(Modifier.weight(1f)) {
                                ChatAgentRow(chat, 2, 1, onClick = ::toggle)
                                if (chat.chat.summary?.inbox?.pushEnabled == false) {
                                    Text("Push notifications muted", style = MaterialTheme.typography.labelMedium)
                                }
                                chat.chat.summary?.inbox?.untilMs?.let { Text(inboxDate(it), style = MaterialTheme.typography.labelMedium) }
                            }
                            if (!chat.needsYou) Checkbox(checked, onCheckedChange = { toggle() })
                        }
                    }
                }
            }
            if (progress != null) {
                Toast(progress.orEmpty(), ToastLead.Progress, compact = true)
            } else {
                outcome?.let {
                    Toast(
                        it,
                        ToastLead.Glyph(
                            if (failures.isEmpty()) Icons.Rounded.Check else Icons.Rounded.Warning,
                            if (failures.isEmpty()) Tokens.Status.idle.current else Tokens.Tone.held.current,
                        ),
                        compact = undo.isEmpty(),
                        actionLabel = if (undo.isNotEmpty()) "Undo" else null,
                        onAction = if (undo.isEmpty()) null else ({ runJobs(undo) }),
                        onClick = { outcome = null },
                    )
                }
                if (chosen.isNotEmpty()) {
                    InboxSelectionBar(chosen.count { it.allowsInbox(InboxAction.SNOOZE) }, chosen.count { it.allowsInbox(InboxAction.SETTLE) },
                        chosen.count { it.unread }, chosen.count { it.allowsInbox(InboxAction.WAKE) }, request.folder == InboxFolder.SETTLED,
                        chosen.count { it.allowsInbox(InboxAction.MUTE_PUSH) },
                        chosen.count { it.allowsInbox(InboxAction.UNMUTE_PUSH) }) {
                        if (it == InboxAction.SNOOZE) picking = true else submit(it)
                    }
                }
            }
        }
    }
    if (picking) SnoozeTime({ picking = false }) { picking = false; submit(InboxAction.SNOOZE, it) }
}

@Composable
private fun SnoozeTime(dismiss: () -> Unit, submit: (Long) -> Unit) {
    val context = LocalContext.current
    val now = remember { ZonedDateTime.now() }
    var date by remember { mutableStateOf(now.plusHours(1)) }
    var duration by remember { mutableStateOf("") }
    val minutes = duration.toLongOrNull()?.takeIf { it in 1..525600 }
    val until = (minutes?.let { now.plusMinutes(it) } ?: date).toInstant().toEpochMilli()
    fun pick(value: ZonedDateTime) { duration = ""; date = value.withSecond(0).withNano(0) }
    AlertDialog(onDismissRequest = dismiss, title = { Text("Snooze") }, text = {
        Column(Modifier.verticalScroll(rememberScrollState())) {
            TextButton(onClick = { pick(now.plusHours(1)) }) { Text("In one hour") }
            if (now.hour < 14) TextButton(onClick = { pick(now.withHour(14).withMinute(0)) }) { Text("This afternoon") }
            TextButton(onClick = { pick(now.plusDays(1).withHour(9).withMinute(0)) }) { Text("Tomorrow at 9 AM") }
            TextButton(onClick = {
                DatePickerDialog(context, { _, y, m, d ->
                    TimePickerDialog(context, { _, h, minute ->
                        pick(ZonedDateTime.of(y, m + 1, d, h, minute, 0, 0, now.zone))
                    }, date.hour, date.minute, DateFormat.is24HourFormat(context)).show()
                }, date.year, date.monthValue - 1, date.dayOfMonth).show()
            }) { Text("Custom date and time") }
            OutlinedTextField(duration, { duration = it.take(6) }, label = { Text("Or minutes from now") }, singleLine = true)
            Text("Work continues. Approvals, questions, errors and new messages wake chats early.")
            Text(inboxDate(until), style = MaterialTheme.typography.titleSmall)
        }
    }, confirmButton = {
        TextButton(enabled = (duration.isEmpty() || minutes != null) && until > System.currentTimeMillis(), onClick = { submit(until) }) { Text("Snooze") }
    }, dismissButton = { TextButton(onClick = dismiss) { Text("Cancel") } })
}
