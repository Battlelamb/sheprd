package org.sheprd.remote.ui.design

import android.content.Context
import android.net.Uri
import android.provider.OpenableColumns
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.layout.Row
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import org.sheprd.model.ChatCommand
import org.sheprd.model.ChatItem
import org.sheprd.remote.data.FleetController

/** Selection and upload ID live only with this question. Never enter ChatDrafts. */
internal class QuestionFileState {
    var uri by mutableStateOf<Uri?>(null)
    var label by mutableStateOf("")
    var upload by mutableStateOf<String?>(null)
    var busy by mutableStateOf(false)
    var locked by mutableStateOf(false)
        private set
    var error by mutableStateOf<String?>(null)
    val selected get() = uri != null

    fun clear() {
        uri = null
        upload = null
        label = ""
        error = null
    }

    suspend fun answer(fleet: FleetController, item: ChatItem, id: Long, token: String, text: String): String? {
        val handle = upload ?: return "Attach the file again."
        return try {
            val (client, bearer) = fleet.sessionFor(item.key.device)
            if (client.fingerprint != item.computer.fingerprint) return "Computer changed. Reopen this question."
            val command = ChatCommand.AnswerWithFile(id, token, text, handle)
            client.sendCommand(command, item.key.pane, bearer).also { if (it == null) { clear(); locked = true } }
        } catch (e: CancellationException) {
            throw e
        } catch (e: Exception) {
            if (e is org.sheprd.remote.net.RemoteStatusException && e.statusCode == 400) {
                upload = null
                error = "File unavailable. Retry the upload or replace the file."
                null
            } else {
                locked = true
                "Answer unconfirmed. Check the chat before answering again."
            }
        }
    }
}

@Composable
internal fun QuestionFilePicker(
    state: QuestionFileState, item: ChatItem, id: Long, token: String, fleet: FleetController,
    sending: Boolean, selected: () -> Unit,
) {
    val context = LocalContext.current
    val scope = rememberCoroutineScope()
    fun stage(uri: Uri) {
        selected()
        state.clear()
        state.uri = uri
        state.busy = true
        scope.launch {
            try {
                val (name, bytes) = readAnswerFile(context, uri)
                state.label = name
                val (client, bearer) = fleet.sessionFor(item.key.device)
                check(client.fingerprint == item.computer.fingerprint)
                state.upload = client.uploadAnswerFile(item.key.pane, id, token, name, bytes, bearer)
            } catch (e: CancellationException) {
                throw e
            } catch (_: Exception) {
                state.error = "Upload failed. Check the connection and file (16 MiB max)."
            } finally { state.busy = false }
        }
    }
    val picker = rememberLauncherForActivityResult(ActivityResultContracts.OpenDocument()) {
        if (it != null) stage(it)
    }
    val enabled = !sending && !state.busy && !state.locked
    if (state.selected) {
        QuestionFileRow(state.label, state.busy, state.upload != null, enabled) { state.clear() }
    }
    state.error?.let { Text(it, color = MaterialTheme.colorScheme.error) }
    Row {
        if (state.error != null) {
            TextButton(enabled = enabled, onClick = { state.uri?.let(::stage) }) { Text("Retry upload") }
        }
        TextButton(enabled = enabled, onClick = { picker.launch(arrayOf("*/*")) }) {
            Text(if (state.selected) "Replace file" else "Attach file")
        }
    }
    Text("Uploads to this computer for this answer only. Up to 16 MiB.", style = MaterialTheme.typography.bodySmall)
}

@Composable
internal fun QuestionFileRow(name: String, busy: Boolean, ready: Boolean, enabled: Boolean, remove: () -> Unit) {
    Row(verticalAlignment = androidx.compose.ui.Alignment.CenterVertically) {
        val status = when {
            busy -> "Uploading…"
            ready -> "Ready on computer"
            else -> "Not uploaded"
        }
        Text(listOf(name, status).filter { it.isNotEmpty() }.joinToString(" · "), Modifier.weight(1f))
        TextButton(enabled = enabled, onClick = remove) { Text("Remove") }
    }
}

private suspend fun readAnswerFile(context: Context, uri: Uri) = withContext(Dispatchers.IO) {
    require(uri.scheme == "content")
    val resolver = context.contentResolver
    val name = resolver.query(uri, arrayOf(OpenableColumns.DISPLAY_NAME), null, null, null)?.use {
        if (it.moveToFirst()) it.getString(0) else null
    } ?: "document"
    val limit = 16 * 1024 * 1024
    val bytes = requireNotNull(resolver.openInputStream(uri)).use { input ->
        val block = ByteArray(limit + 1)
        var count = 0
        while (count < block.size) {
            val n = input.read(block, count, block.size - count)
            if (n <= 0) break
            count += n
        }
        require(count in 1..limit)
        block.copyOf(count)
    }
    name to bytes
}
