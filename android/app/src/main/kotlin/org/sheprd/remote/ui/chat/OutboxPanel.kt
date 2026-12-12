package org.sheprd.remote.ui.chat

import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Button
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.ModalBottomSheet
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.LifecycleResumeEffect
import kotlinx.coroutines.Job
import kotlinx.coroutines.launch
import org.sheprd.model.PaneKey
import org.sheprd.model.Computer
import org.sheprd.remote.data.ChatViewState
import org.sheprd.remote.data.DeliveryTarget
import org.sheprd.remote.data.FleetController
import org.sheprd.remote.data.SavedPrompt
import org.sheprd.remote.ui.design.Tokens

@Composable
internal fun ComputerOutbox(fleet: FleetController, pc: Computer) {
    val saved by fleet.outbox.rows.collectAsState()
    LaunchedEffect(pc.device) { fleet.outbox.load() }
    Column {
        saved.filter { !it.expired && it.message.key.device == pc.device && it.message.pin == pc.fingerprint.hex }
            .groupBy { it.message.key }.forEach { (key, rows) ->
                Text("Saved in ${key.pane}", style = MaterialTheme.typography.titleSmall)
                OutboxPanel(fleet, key, rows, ChatViewState(key), false, pc.name)
            }
    }
}

@Composable
internal fun OutboxRow(number: Int, text: String, pictures: Int, locked: Boolean, edit: () -> Unit, remove: () -> Unit) {
    Column(Modifier.fillMaxWidth()) {
        Text("$number.  $text", maxLines = 3)
        if (pictures > 0) Text("$pictures attached", style = MaterialTheme.typography.labelMedium)
        if (!locked) Row {
            Spacer(Modifier.weight(1f))
            TextButton(onClick = edit) { Text("Edit") }
            TextButton(onClick = remove) { Text("Remove", color = MaterialTheme.colorScheme.error) }
        }
    }
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
internal fun OutboxPanel(
    fleet: FleetController,
    key: PaneKey,
    rows: List<SavedPrompt>,
    chatState: ChatViewState,
    online: Boolean,
    name: String,
) {
    val box = fleet.outbox
    val scope = rememberCoroutineScope()
    var job by remember(key) { mutableStateOf<Job?>(null) }
    var expanded by remember(key) { mutableStateOf(true) }
    var editing by remember(key) { mutableStateOf<SavedPrompt?>(null) }
    var removing by remember(key) { mutableStateOf<SavedPrompt?>(null) }
    var duplicate by remember(key) { mutableStateOf<SavedPrompt?>(null) }
    val progress by box.progress.collectAsState()
    val error by box.error.collectAsState()
    LifecycleResumeEffect(key) {
        scope.launch { box.load() }
        onPauseOrDispose { job?.cancel() }
    }
    error?.let { Text(it, color = MaterialTheme.colorScheme.error) }
    val first = rows.firstOrNull() ?: return
    val head = first.message
    val chat = chatState.transcript
    val cursor = chatState.cursor
    val step = progress[key]
    Surface(
        shape = RoundedCornerShape(Tokens.Radius.md),
        color = MaterialTheme.colorScheme.surfaceContainerLow,
    ) {
        Column(Modifier.fillMaxWidth().padding(horizontal = Tokens.Space.l)) {
            TextButton(onClick = { expanded = !expanded }) {
                Text("On this phone · ${rows.size}  " + if (expanded) "⌃" else "⌄")
            }
            if (expanded) Column(Modifier.heightIn(max = 168.dp).verticalScroll(rememberScrollState())) {
                rows.forEachIndexed { index, row ->
                    HorizontalDivider()
                    OutboxRow(index + 1, row.message.text, row.pictures.size, row.message.uncertain || step != null,
                        { editing = row }, { removing = row })
                }
            }
            when {
                step != null -> Text(step)
                head.uncertain -> {
                    Text("Delivery unknown. The next message will wait.")
                    TextButton(onClick = { job = scope.launch { box.deliver(fleet, listOf(first), head.target, true) } }) {
                        Text("Check delivery")
                    }
                    Row {
                        TextButton(onClick = { removing = first }) { Text("Forget copy") }
                        TextButton(onClick = { duplicate = first }) { Text("Send another copy…") }
                    }
                }
                !online || cursor == null || chat == null -> Text("Waiting for $name. Saved for up to 7 days.")
                head.target.epoch != cursor.epoch || head.refusal == "gone" -> Text("The original chat is gone or was replaced.")
                !chat.promptDelivery || head.refusal == "unsupported" -> Text("Update the computer and chat to deliver saved messages.")
                chat.auth != null || chat.permissions.isNotEmpty() || chat.readOnly -> Text("Resolve the live request before sending.")
                else -> {
                    val target = DeliveryTarget.of(chat, cursor)
                    val batch = rows.takeWhile { it.message.target == head.target && !it.message.uncertain }
                    head.refusal?.let { Text("Not sent · " + it.replace('_', ' ')) }
                    if (head.target != target) Text("Changed from ${head.target.label} to ${target.label}")
                    if (head.age >= 86_400_000L) Text("Saved over 24 hours ago. Review before sending.")
                    Button(onClick = { job = scope.launch { box.deliver(fleet, batch, target) } }) {
                        Text((if (head.refusal == null) "Send" else "Retry") + " ${batch.size} to $name · ${target.agent}")
                    }
                }
            }
        }
    }
    editing?.let { row ->
        var words by remember(row.id) { mutableStateOf(row.message.text) }
        var pictures by remember(row.id) { mutableStateOf(row.pictures) }
        ModalBottomSheet(onDismissRequest = { editing = null }) {
            Column(Modifier.padding(Tokens.Space.xl).verticalScroll(rememberScrollState())) {
                Text("Edit saved message", style = MaterialTheme.typography.titleLarge)
                OutlinedTextField(value = words, onValueChange = { words = it }, modifier = Modifier.fillMaxWidth())
                pictures.forEachIndexed { index, bytes ->
                    TextButton(onClick = { pictures = pictures - bytes }) { Text("Remove photo ${index + 1}") }
                }
                Row {
                    TextButton(onClick = { editing = null }) { Text("Cancel") }
                    Button(
                        enabled = (words.isNotBlank() || pictures.isNotEmpty()) && !words.trimStart().startsWith("/") &&
                            words.toByteArray().size <= 262144,
                        onClick = {
                            val revised = row.copy(message = row.message.copy(text = words), pictures = pictures)
                            scope.launch { box.edit(revised) }
                            editing = null
                        },
                    ) { Text("Save") }
                }
            }
        }
    }
    (removing ?: duplicate)?.let { row ->
        val remove = removing != null
        fun close() { removing = null; duplicate = null }
        AlertDialog(
            onDismissRequest = ::close,
            title = { Text(if (remove) "Remove the copy on this phone?" else "Risk sending twice?") },
            text = { Text(if (row.message.uncertain) "The first message may still run. Check the chat first." else row.message.text) },
            confirmButton = {
                TextButton(onClick = {
                    scope.launch { box.edit(row, remove = remove, duplicate = !remove) }
                    close()
                }) { Text(if (remove) "Remove" else "Prepare another copy", color = MaterialTheme.colorScheme.error) }
            },
            dismissButton = { TextButton(onClick = ::close) { Text("Cancel") } },
        )
    }
}
