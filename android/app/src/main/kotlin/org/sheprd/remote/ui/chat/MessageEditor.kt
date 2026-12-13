package org.sheprd.remote.ui.chat

import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.PickVisualMediaRequest
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.Button
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.ModalBottomSheet
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.runtime.remember
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import coil3.compose.AsyncImage
import coil3.request.CachePolicy
import coil3.request.ImageRequest
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.launch
import org.sheprd.model.ChatCommand
import org.sheprd.model.PaneKey
import org.sheprd.model.Queued
import org.sheprd.remote.data.ChatViewState
import org.sheprd.remote.data.FleetController
import org.sheprd.remote.data.readPictures
import org.sheprd.remote.ui.design.Tokens

/** Independent of ChatDrafts and the shared composer, even while the row disappears. */
internal class MessageEdit(
    initial: String, pictures: List<ByteArray>, val original: Queued? = null, val pin: String? = null,
) {
    var text by mutableStateOf(initial)
    var photos by mutableStateOf(pictures)
    var keep by mutableStateOf(original?.attachments?.indices?.toList().orEmpty())
    var folded by mutableStateOf(false)
    var progress by mutableStateOf<String?>(null)
    var error by mutableStateOf<String?>(null)
    var unknown by mutableStateOf(false)

    val valid get() = (text.isNotBlank() || photos.isNotEmpty() || keep.isNotEmpty()) &&
        !text.trimStart().startsWith("/") && text.toByteArray().size <= 262144

    fun matches(row: Queued?) = row != null && !row.steered && row.id == original?.id &&
        row.editToken != null && row.editToken == original.editToken
}

@Composable
internal fun HostMessageEditor(
    fleet: FleetController, key: PaneKey, state: ChatViewState, edit: MessageEdit, close: () -> Unit,
) {
    val row = edit.original ?: return
    val live = state.transcript?.queued?.find { it.id == row.id }
    MessageEditor(
        edit, close, online = state.connected && state.transcript?.readOnly == false,
        conflict = state.connected && !edit.matches(live),
    ) {
        val (client, bearer) = fleet.sessionFor(key.device)
        if (client.fingerprint.hex != edit.pin) return@MessageEditor "Computer changed. Reopen the chat."
        val uploads = edit.photos.mapIndexed { index, bytes ->
            edit.progress = "Uploading photo ${index + 1} of ${edit.photos.size}…"
            client.uploadChatImage(bytes, key.pane, bearer)
        }
        edit.progress = "Saving on computer…"
        val command = ChatCommand.EditQueued(row.id, requireNotNull(row.editToken), edit.text, edit.keep, uploads)
        try {
            client.sendCommand(command, key.pane, bearer)
        } catch (e: CancellationException) {
            throw e
        } catch (e: Exception) {
            if (e is org.sheprd.remote.net.RemoteStatusException && e.statusCode == 400) {
                return@MessageEditor e.message ?: "Review the edit and photos."
            }
            edit.unknown = true
            "Save unconfirmed. Check the queue before editing again."
        }
    }
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
internal fun MessageEditor(
    edit: MessageEdit, close: () -> Unit, online: Boolean = true, conflict: Boolean = false,
    save: suspend () -> String?,
) {
    val scope = rememberCoroutineScope()
    val context = LocalContext.current
    val busy = edit.progress != null
    val review = conflict || edit.unknown
    var replace by remember { mutableStateOf<Int?>(null) }
    val picker = rememberLauncherForActivityResult(ActivityResultContracts.PickVisualMedia()) { uri ->
        if (uri != null) {
            edit.progress = "Preparing photo…"
            scope.launch {
                try {
                    val bytes = readPictures(context, listOf(uri)).single()
                    val index = replace
                    if (index != null && index in edit.photos.indices) {
                        edit.photos = edit.photos.toMutableList().also { it[index] = bytes }
                    } else if (edit.keep.size + edit.photos.size < 4) {
                        edit.photos = edit.photos + listOf(bytes)
                    }
                    edit.error = null
                } catch (e: CancellationException) {
                    throw e
                } catch (_: Exception) {
                    edit.error = "Couldn’t read that photo. Choose an image under 3.5 MB."
                } finally { edit.progress = null }
            }
        }
    }
    fun pick(index: Int?) {
        replace = index
        picker.launch(PickVisualMediaRequest(ActivityResultContracts.PickVisualMedia.ImageOnly))
    }
    ModalBottomSheet(onDismissRequest = { if (!busy) { if (review) edit.folded = true else close() } }) {
        Column(
            Modifier.padding(Tokens.Space.xl).imePadding().verticalScroll(rememberScrollState()),
            verticalArrangement = Arrangement.spacedBy(Tokens.Space.m),
        ) {
            Text(if (edit.original == null) "Edit saved message" else "Edit queued message", style = MaterialTheme.typography.titleLarge)
            OutlinedTextField(edit.text, { edit.text = it }, enabled = !busy, modifier = Modifier.fillMaxWidth(), label = { Text("Message") })
            edit.keep.forEach { index ->
                val name = edit.original?.attachments?.get(index)?.path?.substringAfterLast('/')
                Row(verticalAlignment = Alignment.CenterVertically) {
                    Text("$name · On computer", Modifier.weight(1f), maxLines = 2)
                    TextButton(enabled = !busy, onClick = { edit.keep = edit.keep - index }) { Text("Remove") }
                }
            }
            edit.photos.forEachIndexed { index, bytes ->
                Row(verticalAlignment = Alignment.CenterVertically) {
                    val preview = remember(bytes, context) {
                        ImageRequest.Builder(context).data(bytes)
                            .memoryCachePolicy(CachePolicy.DISABLED).diskCachePolicy(CachePolicy.DISABLED).build()
                    }
                    AsyncImage(preview, "Photo ${index + 1}", Modifier.size(Tokens.Size.tapTargetAndroid))
                    TextButton(enabled = !busy, onClick = { pick(index) }) { Text("Replace") }
                    TextButton(enabled = !busy, onClick = { edit.photos = edit.photos.filterIndexed { j, _ -> j != index } }) { Text("Remove") }
                }
            }
            if (edit.keep.size + edit.photos.size < 4 && !review) {
                TextButton(enabled = !busy, onClick = { pick(null) }) { Text("Add photo") }
            }
            Text(when {
                review -> "The original changed or may have started. Keep this edit until you leave the chat."
                !online -> "Reconnect to save this edit."
                edit.original == null -> "Review before sending from this phone."
                else -> "Keeps its place. The original can start while you edit."
            }, style = MaterialTheme.typography.bodySmall)
            edit.progress?.let { Text(it) }
            edit.error?.let { Text(it, color = MaterialTheme.colorScheme.error) }
            Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.End) {
                TextButton(enabled = !busy, onClick = close) { Text(if (review) "Discard edit" else "Cancel") }
                if (review) {
                    Button(enabled = !busy, onClick = { edit.folded = true }) { Text("Keep for review") }
                } else {
                    Button(enabled = online && !busy && edit.valid, onClick = {
                        edit.progress = "Saving…"
                        edit.error = null
                        scope.launch {
                            try {
                                edit.error = save()
                                if (edit.error == null) close()
                            } catch (e: CancellationException) {
                                throw e
                            } catch (_: Exception) {
                                edit.error = "Couldn’t prepare the edit. Check the connection and photos."
                            } finally { edit.progress = null }
                        }
                    }) { Text("Save") }
                }
            }
        }
    }
}
