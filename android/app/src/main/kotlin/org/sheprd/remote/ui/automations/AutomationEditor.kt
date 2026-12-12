package org.sheprd.remote.ui.automations

import androidx.compose.foundation.layout.*
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Modifier
import androidx.compose.ui.text.font.FontFamily
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.launch
import org.sheprd.model.*
import org.sheprd.remote.data.FleetController
import org.sheprd.remote.ui.DetailRoute
import org.sheprd.remote.ui.design.SectionHeader
import org.sheprd.remote.ui.design.Tokens

@Composable
internal fun AutomationEditor(
    fleet: FleetController, route: DetailRoute.Automations, host: String,
    inventory: AutomationInventory, fresh: Boolean, back: () -> Unit, push: (DetailRoute) -> Unit,
) {
    val script = inventory.scripts.firstOrNull { it.id == route.script }
    if (route.script != null && script?.source == null) {
        Text("This script has changed or requires desktop editing.")
        return
    }
    val scope = rememberCoroutineScope()
    val initialRepo = script?.repo ?: route.repo?.takeIf { it in inventory.repos } ?: inventory.targets.firstOrNull { it.workspace == route.workspace }?.repo ?: inventory.repos.firstOrNull()
    if (initialRepo == null) {
        Text("Register a repository on $host first.")
        return
    }
    val watch = route.watch
    val seed = if (watch != null && route.script == null) {
        inventory.watchDraft(route.watchPane.orEmpty(), watch) ?: run {
            Text("Reconnect the original chat and refresh.")
            return
        }
    } else null
    val returning = remember(route) { route.returningDraft }
    var draft by remember {
        mutableStateOf(returning ?: seed ?: script?.form ?: AutomationDraft(initialRepo, script?.name.orEmpty(), script?.hash, script?.source,
            "", "notify", "at", "09:00", "weekdays", "", false))
    }
    var code by remember { mutableStateOf((returning?.source ?: script?.source).orEmpty()) }
    var preview by remember { mutableStateOf<AutomationAnswer?>(null) }
    var agreed by remember { mutableStateOf(false) }
    var progress by remember { mutableStateOf<String?>(null) }
    var issue by remember { mutableStateOf<String?>(null) }
    var saved by remember { mutableStateOf<String?>(null) }
    var authors by remember { mutableStateOf<List<AgentChoice>>(emptyList()) }
    var author by remember { mutableStateOf("") }
    var workspace by remember { mutableStateOf("") }
    var asking by remember { mutableStateOf(false) }
    var chat by remember { mutableStateOf(route.authorPane) }
    val spaces = inventory.targets.filter { it.repo == draft.repo }
    val enabled = fresh && progress == null
    LaunchedEffect(route.device) {
        if (draft.binding?.watch == null) authors = fleet.newOptions(route.device).getOrNull()?.agents.orEmpty()
    }
    fun send(reviewed: String?) {
        if (!enabled || progress != null) return
        val body = automationIntent(if (reviewed == null) "check" else "save", draft = if (draft.source == null) draft else draft.copy(binding = null), reviewed = reviewed)
        issue = null
        progress = if (reviewed == null) "Checking every path…" else "Saving on $host…"
        scope.launch {
            try {
                val (client, bearer) = fleet.sessionFor(route.device)
                val answer = client.automationAction(bearer, body)
                if (reviewed == null) preview = answer else saved = answer.message ?: "Check the file on $host."
            } catch (e: CancellationException) { throw e }
            catch (e: Exception) { issue = if (reviewed == null) e.message else "Check the file before retrying. ${e.message}" }
            finally { progress = null; agreed = false }
        }
    }
    if (asking) {
        AlertDialog(
            onDismissRequest = { asking = false },
            title = { Text("Start a chat with $author on $host?") },
            text = { Text("Sends your description and can spend tokens. Copy the resulting Luau into this form for review.") },
            confirmButton = {
                TextButton(enabled = enabled, onClick = {
                    asking = false
                    progress = "Starting drafting chat…"
                    val request = NewChatRequest(agent = author, prompt = draft.authorPrompt)
                    scope.launch {
                        try {
                            chat = fleet.startChat(route.device, workspace, request).getOrThrow()
                            draft = draft.copy(source = code)
                            if (chat == null) issue = "Check Home for the new chat before asking again."
                        } catch (e: CancellationException) { throw e }
                        catch (e: Exception) { issue = e.message }
                        finally { progress = null }
                    }
                }) { Text("Send description") }
            },
            dismissButton = { TextButton(onClick = { asking = false }) { Text("Cancel") } },
        )
    }
    Column(Modifier.fillMaxWidth(), verticalArrangement = Arrangement.spacedBy(Tokens.Space.l)) {
        progress?.let { Text(it); LinearProgressIndicator(Modifier.fillMaxWidth()) }
        issue?.let { Text(it, color = MaterialTheme.colorScheme.error) }
        val answer = preview
        if (saved != null) {
            SectionHeader("Waiting for desktop approval")
            Text(saved.orEmpty())
            Button(onClick = back) { Text("Done") }
        } else if (answer != null) {
            SectionHeader("Review plan on $host")
            Text("${draft.repo}/.herdr/automations/${draft.name}.luau")
            if (script != null) Text("Replacing this script suspends its schedule until approved again.")
            SelectionContainer { Text(answer.plan.orEmpty(), fontFamily = FontFamily.Monospace) }
            Text(answer.hash.orEmpty(), style = MaterialTheme.typography.labelSmall)
            SectionHeader("Exact Luau")
            SelectionContainer { Text(answer.source.orEmpty(), fontFamily = FontFamily.Monospace) }
            Text("Approval on the computer is separate. Saving does not start a run.")
            Row {
                Checkbox(checked = agreed, onCheckedChange = { agreed = it })
                Text("I reviewed the scope, steps and limits")
            }
            Button(enabled = enabled && agreed && answer.reviewed != null && answer.plan != null, onClick = { send(answer.reviewed) }) {
                Text("Save for desktop approval")
            }
            TextButton(enabled = enabled, onClick = { preview = null; agreed = false }) { Text("Revise draft") }
        } else if (progress == null && draft.binding?.watch != null) {
            val fixed = requireNotNull(draft.binding)
            val events = requireNotNull(fixed.watch)
            WatchOptions(inventory, draft, events) { draft = draft.copy(binding = fixed.copy(watch = it)) }
            Button(enabled = enabled && events.selected, onClick = { send(null) }) { Text("Check and review plan") }
        } else if (progress == null) {
            if (script == null) {
                Choice("Repository", draft.repo, inventory.repos) { draft = draft.copy(repo = it, binding = null); workspace = "" }
                OutlinedTextField(draft.name, { draft = draft.copy(name = it) }, label = { Text("Filename without .luau") })
            } else Text("${script.repo} · ${script.name}")
            OutlinedTextField(draft.task, { draft = draft.copy(task = it) }, Modifier.fillMaxWidth(),
                label = { Text("Describe the task") }, minLines = 3)
            val pane = chat
            if (pane != null) {
                TextButton(onClick = {
                    route.returningDraft = draft.copy(source = code)
                    route.authorPane = pane
                    push(DetailRoute.Chat(pane, "Draft automation"))
                }) { Text("Open drafting chat") }
                Text("Copy the Luau reply back here for review.")
            } else if (authors.isNotEmpty() && spaces.isNotEmpty()) {
                SectionHeader("Draft with an agent")
                Choice("Author", author.ifEmpty { "Choose an agent" }, authors.map { it.id }) { author = it }
                val labels = spaces.mapIndexed { i, it -> "${i+1} · ${it.label} · ${it.cwd}" }
                Choice("Workspace", spaces.firstOrNull { it.workspace == workspace }?.label ?: "Select one", labels) {
                    workspace = spaces[labels.indexOf(it)].workspace
                }
                TextButton(enabled = enabled && author.isNotEmpty() && spaces.any { it.workspace == workspace } && draft.task.isNotBlank(),
                    onClick = { asking = true }) { Text("Ask for a draft") }
            }
            if (script == null || script.form != null) {
                Row {
                    Checkbox(checked = draft.source != null, onCheckedChange = { draft = draft.copy(source = if (it) code else null) })
                    Text("Use Luau source")
                }
            }
            if (draft.source != null) {
                OutlinedTextField(code, { code = it; draft = draft.copy(source = it) }, Modifier.fillMaxWidth(),
                    minLines = 8, label = { Text("Luau · Edit the trigger and time zone here") })
                Text("For at and cron use tz = \"Europe/Paris\" or omit tz for host time. Preserve existing actions.")
            } else {
                Choice("Action", draft.agent, listOf("notify", "claude", "codex")) { if (draft.agent != it) draft = draft.copy(agent = it, binding = null) }
                if (draft.agent != "notify" && draft.kind in listOf("manual", "at", "every", "cron")) {
                    AutomationDestination(spaces, draft) { draft = it }
                }
                if (draft.agent != "notify" && draft.binding == null) {
                    Row { Checkbox(draft.reuse, { draft = draft.copy(reuse = it) }); Text("Reuse this script’s chat") }
                    Text("Runs per open workspace. Busy reused chats queue the prompt. Limit of one agent per run.")
                }
                Choice("When", draft.kind, AutomationDraft.triggers.keys.toList()) {
                    draft = draft.copy(kind = it, value = AutomationDraft.triggers.getValue(it),
                        binding = if (it in listOf("commit","push","pr")) null else draft.binding)
                }
                if (draft.kind == "pr") {
                    Choice("PR event", draft.value, AutomationDraft.events) { draft = draft.copy(value = it) }
                    Text("Notifications for non-fork PRs with agents, once per head commit.")
                } else if (draft.kind != "manual") {
                    val label = when (draft.kind) {
                        "at" -> "Time (HH:mm)"
                        "every" -> "Interval (1m–30d)"
                        "cron" -> "Five-field cron"
                        else -> "Debounce (10s–1h)"
                    }
                    OutlinedTextField(draft.value, { draft = draft.copy(value = it) }, label = { Text(label) })
                    if (draft.kind == "at") OutlinedTextField(draft.days, { draft = draft.copy(days = it) }, label = { Text("Days") })
                    if (draft.kind == "at" || draft.kind == "cron") {
                        OutlinedTextField(draft.zone, { draft = draft.copy(zone = it) }, label = { Text("Host time zone or enter Europe/Paris") })
                    }
                }
            }
            Button(enabled = enabled && draft.name.isNotBlank() && (draft.source ?: draft.task).isNotBlank(), onClick = { send(null) }) {
                Text("Check and review plan")
            }
        }
    }
}
