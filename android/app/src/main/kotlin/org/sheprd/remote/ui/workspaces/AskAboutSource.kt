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
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.launch
import org.sheprd.model.*
import org.sheprd.remote.data.FleetController
import org.sheprd.remote.data.files
import org.sheprd.remote.data.promptDestination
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
    val state by fleet.state.collectAsState()
    val choices = state.chatItems.filter { item ->
        item.key.device == key.device && item.workspace.id == key.workspace && chats.any { it.pane == item.key.pane }
    }
    var selected by remember(key) { mutableStateOf(choices.singleOrNull()?.promptDestination) }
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
        val destination = if (new) null else selected ?: return
        sending = true
        error = null
        val prompt = question + "\n\nWorktree " + context + "\n" + excerpt.split('\n').joinToString("\n") { "> $it" }
        scope.launch {
            try {
                destination?.validate(fleet)
                val current = fleet.files(key, route.query("read").copy(path = doc.path))
                if (current.document?.revision != doc.revision) {
                    error = "Source changed. Reopen the file and select the current lines."
                    return@launch
                }
                if (destination == null) {
                    val (client, bearer) = fleet.sessionFor(key.device)
                    val created = client.startChat(
                        NewChatRequest(
                            agent = agent,
                            prompt = prompt,
                            origin = PromptOrigin.phoneApp(fleet.settings.value.shortcuts.hints()),
                        ),
                        key.workspace,
                        bearer,
                    )
                    if (!created.prompted) {
                        selected = null
                        new = false
                        error = "Chat created. Check it before retrying the message."
                        return@launch
                    }
                } else {
                    error = destination.send(fleet, prompt)
                    if (error != null) return@launch
                }
                close()
            } catch (e: CancellationException) {
                throw e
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
                } else choices.forEach { item ->
                    val target = item.promptDestination
                    FilterChip(selected == target, { selected = target }, { Text(item.chat.title) }, enabled = !sending)
                }
                Text(context, style = MaterialTheme.typography.labelMedium)
                Text(excerpt, fontFamily = FontFamily.Monospace)
            }
            error?.let { Text(it, color = MaterialTheme.colorScheme.error) }
            if (sending) { LinearProgressIndicator(); Text("Checking source and sending") }
            ComposerBar(
                value = question, onValueChange = { if (!sending) question = it }, placeholder = "Ask about these lines",
                action = ComposerAction.SEND, onAction = ::send, attach = {},
                actionEnabled = !sending && question.isNotBlank() && if (new) agent.isNotEmpty() else choices.any { it.promptDestination == selected },
            )
        }
    }
}
