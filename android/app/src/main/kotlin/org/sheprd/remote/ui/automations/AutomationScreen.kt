package org.sheprd.remote.ui.automations

import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.filled.ArrowBack
import androidx.compose.material.icons.filled.*
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Modifier
import androidx.compose.ui.text.font.FontFamily
import androidx.lifecycle.compose.LifecycleResumeEffect
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.delay
import kotlinx.coroutines.isActive
import kotlinx.coroutines.launch
import org.sheprd.model.*
import org.sheprd.remote.data.FleetController
import org.sheprd.remote.data.MachineLinkState
import org.sheprd.remote.ui.DetailRoute
import org.sheprd.remote.ui.design.Pill
import org.sheprd.remote.ui.design.SectionHeader
import org.sheprd.remote.ui.design.Tokens
import org.sheprd.remote.ui.design.current
import java.text.DateFormat
import java.util.Date

private fun date(seconds: Long) = DateFormat.getDateTimeInstance(DateFormat.SHORT, DateFormat.SHORT).format(Date(seconds * 1000))
private data class Confirmation(val label: String, val description: String, val body: String, val start: Boolean)

@OptIn(ExperimentalMaterial3Api::class)
@Composable
internal fun AutomationScreen(
    fleet: FleetController, route: DetailRoute.Automations, onBack: () -> Unit, push: (DetailRoute) -> Unit,
) {
    val state by fleet.state.collectAsState()
    val machine = state.machines.firstOrNull { it.computer.device == route.device }
    val online = machine?.status == MachineLinkState.ONLINE
    val host = machine?.computer?.name ?: "Computer"
    var inventory by remember(route) { mutableStateOf<AutomationInventory?>(null) }
    var record by remember(route) { mutableStateOf<AutomationRecord?>(null) }
    var project by remember(route) { mutableStateOf<String?>(null) }
    var selected by remember(route) { mutableStateOf(false) }
    var issue by remember { mutableStateOf<String?>(null) }
    var message by remember { mutableStateOf<String?>(null) }
    var refresh by remember { mutableIntStateOf(0) }
    var last by remember { mutableStateOf<String?>(null) }
    var loading by remember { mutableStateOf(false) }
    var busy by remember { mutableStateOf(false) }
    var submission by remember(route) { mutableStateOf<PendingAutomationRun?>(null) }
    var confirm by remember { mutableStateOf<Confirmation?>(null) }
    var active by remember { mutableStateOf(false) }
    val scope = rememberCoroutineScope()
    LifecycleResumeEffect(route) {
        active = true
        onPauseOrDispose { active = false }
    }
    LaunchedEffect(route, online, machine?.activeOrigin, active, refresh) {
        loading = false
        confirm = null
        if (machine == null || machine.status == MachineLinkState.REVOKED) inventory = null
        if (!online || !active) {
            record = null
            if (route.script != null && !route.editing) inventory = null
            return@LaunchedEffect
        }
        do {
            loading = true
            try {
                val (client, bearer) = fleet.sessionFor(route.device)
                val id = route.run
                if (id != null) {
                    val response = client.automationRun(bearer, id)
                    if (!isActive) return@LaunchedEffect
                    record = response
                } else {
                    val response = client.automations(bearer, route.script)
                    if (!isActive) return@LaunchedEffect
                    submission?.let {
                        submission = it.afterRefresh(response.scripts.firstOrNull()?.runs.orEmpty())
                        if (submission == null) message = null
                    }
                    inventory = response
                    if (!selected) {
                        project = response.targets.firstOrNull { it.workspace == route.workspace }?.repo
                        selected = true
                    }
                }
                issue = null
                last = DateFormat.getTimeInstance().format(Date())
            } catch (e: CancellationException) {
                throw e
            } catch (e: Exception) {
                submission = submission?.copy(remaining = 0)
                issue = "${e.message} · Check that this computer supports mobile automations."
                break
            } finally { loading = false }
            if (route.editing || (submission?.waiting != true && record?.run?.state != "running" && inventory?.scripts?.none { it.running != null } != false)) break
            do { delay(if (submission?.waiting == true) 2000L else 5000L) } while (busy || confirm != null)
        } while (isActive)
    }
    val data = inventory
    val script = data?.scripts?.firstOrNull()
    val fresh = active && online && !loading && !busy && issue == null
    Scaffold(topBar = {
        TopAppBar(
            title = { Text(when {
                route.watch != null && route.script == null -> "Watch for changes"
                route.editing -> if (route.script == null) "New automation" else "Edit automation"
                route.run != null -> "Run #${route.run}"
                route.script != null -> script?.name ?: "Automation"
                else -> "Automations"
            }) },
            navigationIcon = { IconButton(onClick = onBack) { Icon(Icons.AutoMirrored.Filled.ArrowBack, "Back") } },
            actions = {
                if (!route.editing) {
                    IconButton(enabled = online && !busy && !loading, onClick = { refresh++ }) { Icon(Icons.Default.Refresh, "Refresh") }
                    if (route.watch == null && route.script == null && route.run == null && !data?.repos.isNullOrEmpty()) {
                        IconButton(enabled = fresh, onClick = { push(route.copy(editing = true,
                            repo = project?.takeIf { it.isNotEmpty() })) }) {
                            Icon(Icons.Default.Add, "New automation")
                        }
                    }
                }
            },
        )
    }) { padding ->
        LazyColumn(
            modifier = Modifier.padding(padding).fillMaxSize(),
            contentPadding = PaddingValues(Tokens.Space.xl),
            verticalArrangement = Arrangement.spacedBy(Tokens.Space.l),
        ) {
            item {
                Text(host, style = MaterialTheme.typography.titleMedium)
                last?.let { Text("Last checked $it", style = MaterialTheme.typography.labelMedium) }
                if (!online) Text("Offline · No changes will be queued")
                if (loading || busy) {
                    Text(if (busy) "Submitting to $host…" else "Reading automations…")
                    LinearProgressIndicator(Modifier.fillMaxWidth())
                }
                issue?.let { Text(it, color = MaterialTheme.colorScheme.error) }
                message?.let { Text(it) }
                submission?.let {
                    if (it.waiting) Text("Waiting for a new run in history…")
                    else {
                        Text("Submission unresolved. Check history on this computer before running again.")
                        TextButton(enabled = fresh, onClick = { submission = null; message = null }) { Text("I checked history") }
                    }
                }
                if (data != null && !data.ready) Text(if (data.paused) "Scheduling paused on this computer" else "Scheduler stopped. Start it on the computer.")
            }
            when {
                route.run != null -> record?.let { result ->
                    val run = result.run
                    item {
                        SectionHeader("${run.state} · ${run.trigger ?: run.reason}")
                        Text(date(run.started))
                        run.finished?.let { Text("${it - run.started}s · ${run.tokens ?: "Unknown"} agent tokens") }
                        run.detail?.let { Text(it) }
                    }
                    items(result.steps, key = { it.position }) { step ->
                        Card(Modifier.fillMaxWidth()) {
                            Column(Modifier.padding(Tokens.Space.xl), verticalArrangement = Arrangement.spacedBy(Tokens.Space.m)) {
                                Text("Step ${step.position} · ${step.state}", style = MaterialTheme.typography.titleMedium)
                                Text(step.summary)
                                step.exit?.let { Text("Exit $it") }
                                if (step.log.isNotEmpty()) {
                                    Text("Output tail · up to 16 KiB, 200 lines", style = MaterialTheme.typography.labelMedium)
                                    SelectionContainer { Text(step.log, fontFamily = FontFamily.Monospace, style = MaterialTheme.typography.bodySmall) }
                                }
                                if (step.hadAgent && step.agent == null) Text("Original agent no longer available")
                                step.agent?.let { agent ->
                                    val ws = machine?.home?.workspaces?.firstOrNull { it.id == agent.workspace }
                                    val live = if (agent.chat) ws?.chats?.any { it.pane == agent.pane }
                                        else ws?.terminals?.any { term -> term.panes.any { it.pane == agent.pane } }
                                    if (live == true) TextButton(enabled = fresh, onClick = {
                                        val key = PaneKey(route.device, agent.pane)
                                        push(if (agent.chat) DetailRoute.Chat(key, "Automation") else DetailRoute.Term(key, "Automation"))
                                    }) { Text(if (agent.chat) "Open agent" else "Open terminal") }
                                    else Text("Original agent no longer available")
                                }
                            }
                        }
                    }
                }
                data == null -> Unit
                route.editing -> item {
                    AutomationEditor(fleet, route, host, data, fresh, onBack, push)
                }
                route.watch != null && route.script == null -> item {
                    val watch = route.watch
                    val seed = data.watchDraft(route.watchPane.orEmpty(), watch)
                    val existing = data.scripts.firstOrNull {
                        val events = it.binding?.watch
                        events != null && it.binding?.chat == seed?.binding?.chat &&
                            events.number == watch.number && events.slug.equals(watch.slug, true)
                    }
                    when {
                        seed == null -> Text("Connect an eligible chat in an open, registered checkout. Update the computer if needed.")
                        existing != null -> {
                            TextButton(enabled = fresh, onClick = { push(DetailRoute.Automations(route.device, script = existing.id)) }) {
                                Text("Manage watch #${watch.number} · ${existing.state}")
                            }
                            existing.reason?.let { Text(it) }
                        }
                        else -> Button(enabled = fresh, onClick = { push(route.copy(editing = true)) }) {
                            Text("Choose events for #${watch.number}")
                        }
                    }
                }
                route.script == null -> {
                    item {
                        Choice("Project", project?.ifEmpty { "Personal" } ?: "All projects",
                            listOf("All projects", "Personal") + data.repos) {
                            project = when (it) { "All projects" -> null; "Personal" -> ""; else -> it }
                        }
                        Card(Modifier.fillMaxWidth()) {
                            Column(Modifier.padding(Tokens.Space.xl)) {
                                Text("Daily tokens · ${data.today} / ${data.limit}")
                                LinearProgressIndicator(progress = { (data.today.toFloat() / data.limit.coerceAtLeast(1)).coerceIn(0f, 1f) }, modifier = Modifier.fillMaxWidth())
                                Text("${data.agents} concurrent agents · Host local day", style = MaterialTheme.typography.labelMedium)
                            }
                        }
                    }
                    val rows = data.scripts.filter { project == null || it.repo.orEmpty() == project }
                    if (rows.isEmpty()) item { Text(if (data.repos.isEmpty()) "No automations. Choose repositories in Runs on at the computer." else "No automations here. Try another project or create one.") }
                    rows.groupBy { it.repo }.forEach { (repo, scripts) ->
                        item { SectionHeader(repo ?: "Personal", count = scripts.size) }
                        items(scripts, key = { it.id }) { row ->
                            Card(Modifier.fillMaxWidth().clickable(enabled = online) { push(route.copy(script = row.id)) }) {
                                Column(Modifier.padding(Tokens.Space.xl), verticalArrangement = Arrangement.spacedBy(Tokens.Space.xs)) {
                                    Text(row.name, style = MaterialTheme.typography.titleMedium)
                                    if (fresh && data.ready) row.next?.let { Text("Next " + date(it)) }
                                    Text(row.reason ?: row.triggers.firstOrNull()?.label.orEmpty(), style = MaterialTheme.typography.bodyMedium)
                                    row.last?.let { Text("Last · " + date(it.started), style = MaterialTheme.typography.labelMedium) }
                                    Status(row)
                                }
                            }
                        }
                    }
                }
                script != null -> {
                    item {
                        ScriptActions(data, script, route, fresh, submission != null, push) { confirm = it }
                        SectionHeader("Recent runs", count = script.runs.size)
                        if (script.runs.isEmpty()) Text("No runs yet")
                    }
                    items(script.runs, key = { it.id }) { run ->
                        ListItem(headlineContent = { Text("${run.state} · ${date(run.started)}") },
                            supportingContent = { Text(run.detail ?: run.reason) },
                            modifier = Modifier.clickable { push(route.copy(run = run.id)) })
                    }
                }
            }
        }
    }
    confirm?.let { pending ->
        ModalBottomSheet(onDismissRequest = { confirm = null }) {
            LazyColumn(Modifier.fillMaxWidth().padding(Tokens.Space.xl), verticalArrangement = Arrangement.spacedBy(Tokens.Space.l)) {
                item { Text("${pending.label} on $host?", style = MaterialTheme.typography.headlineSmall) }
                item { Text(pending.description) }
                item {
                    Button(enabled = fresh, onClick = {
                        if (busy) return@Button
                        confirm = null
                        busy = true
                        val previous = script?.runs?.maxOfOrNull { it.id } ?: 0L
                        scope.launch {
                            try {
                                val (client, bearer) = fleet.sessionFor(route.device)
                                message = client.automationAction(bearer, pending.body).message
                                if (pending.start) submission = PendingAutomationRun(previous)
                            } catch (e: CancellationException) { throw e }
                            catch (e: Exception) {
                                message = "${e.message} · Check history before trying again."
                                if (pending.start) submission = PendingAutomationRun(previous, remaining = 0)
                            }
                            finally { busy = false; refresh++ }
                        }
                    }) { Text(pending.label) }
                    TextButton(onClick = { confirm = null }) { Text("Cancel") }
                }
            }
        }
    }
}

@Composable
private fun Status(script: AutomationScript) {
    val (tone, ink) = when (script.status) {
        "failed", "halted", "invalid", "stopped" -> Tokens.Status.blocked to Tokens.StatusInk.blocked
        "completed" -> Tokens.Status.done to Tokens.StatusInk.done
        "running", "watching", "needs approval" -> Tokens.Status.working to Tokens.StatusInk.working
        else -> Tokens.Status.unknown to Tokens.StatusInk.unknown
    }
    Pill(script.status.replaceFirstChar { it.uppercase() }, tone = tone.current, toneInk = ink.current)
}

@Composable
internal fun Choice(label: String, current: String, choices: List<String>, change: (String) -> Unit) {
    var open by remember { mutableStateOf(false) }
    Box {
        TextButton(onClick = { open = true }) { Text("$label · $current"); Icon(Icons.Default.ArrowDropDown, null) }
        DropdownMenu(expanded = open, onDismissRequest = { open = false }) {
            choices.forEach { value ->
                DropdownMenuItem(text = { Text(value) }, onClick = { open = false; change(value) })
            }
        }
    }
}

@Composable
private fun ScriptActions(
    data: AutomationInventory, script: AutomationScript, route: DetailRoute.Automations,
    fresh: Boolean, submitted: Boolean, push: (DetailRoute) -> Unit, confirm: (Confirmation) -> Unit,
) {
    var trigger by remember(script.hash) { mutableIntStateOf(0) }
    val spaces = data.spaces(script)
    var target by remember(script.hash) { mutableStateOf(spaces.firstOrNull { it.workspace == route.workspace }?.id) }
    val selected = spaces.firstOrNull { it.id == target }
    val chosen = script.triggers.getOrNull(trigger)
    val needsSpace = chosen?.input == "space"
    val identity = "${script.name} · ${script.repo ?: "Personal"}\nRevision ${script.hash.take(12)}"
    Column(verticalArrangement = Arrangement.spacedBy(Tokens.Space.m)) {
        Text(identity)
        Status(script)
        script.reason?.let { Text(it) }
        if (script.state == "awaiting-approval") Text("Review and approve the full plan on this computer.")
        script.triggers.forEach { t ->
            Text(t.label)
            if (data.ready) t.next?.let { Text("Next " + date(it)) }
        }
        script.caps?.let { Text("${it.agents} agents/run · ${it.seconds}s limit\nDaily tokens ${script.tokens ?: "unknown"} / ${it.tokens}") }
        var expanded by remember { mutableStateOf(false) }
        script.plan?.let {
            TextButton(onClick = { expanded = !expanded }) { Text(if (expanded) "Hide host plan" else "Show host plan") }
            if (expanded) SelectionContainer { Text(it, fontFamily = FontFamily.Monospace) }
        }
        if (!script.verified) Text("Review changed source or worktree setup commands on desktop.")
        val watch = script.binding?.watch
        if (watch != null) {
            Text("${watch.slug} #${watch.number}")
            script.last?.detail?.let { Text(it) }
            Text("Stop watching discards waiting updates. A message already sent continues.")
        }
        if (watch == null && script.canRun && chosen != null) {
            if (script.triggers.size > 1) {
                val labels = script.triggers.map { "${it.index + 1} · ${it.label}" }
                Choice("Trigger", labels[trigger], labels) { trigger = labels.indexOf(it) }
            }
            if (needsSpace) {
                val labels = spaces.mapIndexed { i, it -> "${i + 1} · ${it.label} · ${it.cwd}" }
                Choice("Workspace", selected?.label ?: "Select one", labels) { target = spaces[labels.indexOf(it)].id }
            }
            if (!chosen.supported) Text("Use desktop for this input type.")
            else Button(enabled = fresh && !submitted && data.ready && (!needsSpace || selected != null), onClick = {
                val where = if (needsSpace) "${selected?.label} · ${selected?.cwd}" else "Entire action without an item filter"
                confirm(Confirmation("Run once", "$identity\n${chosen.label}\n$where\nAgent steps can spend tokens. Reused chats may queue prompts.\n\n${script.plan}",
                    automationIntent("run", script, chosen.index, if (needsSpace) selected?.id else null), true))
            }) { Text("Run now") }
        }
        script.running?.let { id ->
            TextButton(enabled = fresh && data.running, onClick = {
                confirm(Confirmation("Stop run #$id", "$identity\nCompleted changes remain.", automationIntent("stop", script), false))
            }) { Text("Stop run #$id") }
        }
        if (script.state in listOf("active", "paused")) {
            val action = if (script.state == "active") "pause" else "resume"
            val label = action.replaceFirstChar { it.uppercase() } + " scheduling"
            TextButton(enabled = fresh && data.ready && (script.state == "active" || script.verified), onClick = {
                confirm(Confirmation(label, "$identity\nOnly future triggers change. Missed firings are skipped.", automationIntent(action, script), false))
            }) { Text(label) }
        }
        if (script.state == "disabled" || script.state == "active" || (watch != null && script.state == "paused")) {
            val action = if (script.state == "disabled") "enable" else "disable"
            val label = if (watch == null) action.replaceFirstChar { it.uppercase() } + " script"
                else if (action == "enable") "Restart watch" else "Stop watching"
            TextButton(enabled = fresh && data.ready && (action == "disable" || script.verified), onClick = {
                confirm(Confirmation(label, "$identity\nOnly future triggers change. Existing runs continue.", automationIntent(action, script), false))
            }) { Text(label) }
        }
        if (script.source != null && script.running == null) {
            TextButton(enabled = fresh, onClick = { push(route.copy(editing = true)) }) { Text("Edit schedule or script") }
        }
    }
}
