package org.sheprd.remote.ui.workspaces

import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Modifier
import androidx.compose.ui.text.font.FontFamily
import kotlinx.coroutines.launch
import org.sheprd.model.*
import org.sheprd.remote.data.FleetController
import org.sheprd.remote.data.files
import org.sheprd.remote.ui.DetailRoute
import org.sheprd.remote.ui.design.ComposerAction
import org.sheprd.remote.ui.design.ComposerBar
import org.sheprd.remote.ui.design.Tokens

@OptIn(ExperimentalMaterial3Api::class)
@Composable
internal fun AskAboutSource(
    fleet: FleetController, route: DetailRoute.Files, doc: WorktreeDocument,
    range: IntRange, excerpt: String, chats: List<Home.ChatRow>, close: () -> Unit,
) {
    val scope = rememberCoroutineScope()
    val key = route.key
    var question by remember { mutableStateOf("") }
    var agents by remember { mutableStateOf(emptyList<AgentChoice>()) }
    var new by remember { mutableStateOf(chats.isEmpty()) }
    var agent by remember { mutableStateOf("") }
    var pane by remember { mutableStateOf(chats.singleOrNull()?.pane.orEmpty()) }
    var error by remember { mutableStateOf<String?>(null) }
    var sending by remember { mutableStateOf(false) }
    val context = route.branch + " · " + doc.path + ":" + range.first + "-" + range.last
    LaunchedEffect(key) {
        fleet.newOptions(key.device).onSuccess {
            agents = it.agents
            agent = agents.firstOrNull()?.id.orEmpty()
        }.onFailure { if (chats.isEmpty()) error = it.message }
    }

    fun send() {
        if (sending) return
        sending = true
        error = null
        val prompt = question + "\n\nWorktree " + context + "\n" + excerpt.split('\n').joinToString("\n") { "> $it" }
        scope.launch {
            try {
                val current = fleet.files(key, route.query("read").copy(path = doc.path))
                if (current.document?.revision != doc.revision) {
                    error = "Source changed. Reopen the file and select the current lines."
                    return@launch
                }
                if (new) {
                    val (client, bearer) = fleet.sessionFor(key.device)
                    val created = client.startChat(NewChatRequest(agent = agent, prompt = prompt), key.workspace, bearer)
                    if (!created.prompted) {
                        pane = created.pane.orEmpty()
                        new = false
                        error = "Chat created. Check it before retrying the message."
                        return@launch
                    }
                } else {
                    if (chats.none { it.pane == pane }) {
                        error = "Choose a chat in this workspace."
                        return@launch
                    }
                    error = fleet.sendChatCommand(PaneKey(key.device, pane), ChatCommand.Prompt(prompt))
                    if (error != null) return@launch
                }
                close()
            } catch (e: Exception) {
                error = e.message ?: "Check the chat before retrying."
            } finally { sending = false }
        }
    }

    ModalBottomSheet(onDismissRequest = { if (!sending) close() }) {
        Column(Modifier.fillMaxWidth().imePadding().padding(Tokens.Space.xl)) {
            Text("Ask agent", style = MaterialTheme.typography.titleLarge)
            Column(Modifier.weight(1f, fill = false).verticalScroll(rememberScrollState())) {
                Row {
                    FilterChip(!new, { new = false }, { Text("Existing chat") }, enabled = !sending)
                    FilterChip(new, { new = true }, { Text("New agent") }, enabled = !sending)
                }
                if (new) agents.forEach { choice ->
                    FilterChip(agent == choice.id, { agent = choice.id }, { Text(choice.name) }, enabled = !sending)
                } else chats.forEach { chat ->
                    FilterChip(pane == chat.pane, { pane = chat.pane }, { Text(chat.title) }, enabled = !sending)
                }
                Text(context, style = MaterialTheme.typography.labelMedium)
                Text(excerpt, fontFamily = FontFamily.Monospace)
            }
            error?.let { Text(it, color = MaterialTheme.colorScheme.error) }
            if (sending) { LinearProgressIndicator(); Text("Checking source and sending") }
            ComposerBar(
                value = question, onValueChange = { if (!sending) question = it }, placeholder = "Ask about these lines",
                action = ComposerAction.SEND, onAction = ::send, attach = {},
                actionEnabled = !sending && question.isNotBlank() && if (new) agent.isNotEmpty() else chats.any { it.pane == pane },
            )
        }
    }
}
