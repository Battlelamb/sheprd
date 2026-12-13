package org.sheprd.remote.ui.settings

import android.content.Context
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.rounded.Code
import androidx.compose.material.icons.rounded.Computer
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.saveable.rememberSaveableStateHolder
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.unit.dp
import kotlinx.coroutines.delay
import kotlinx.serialization.json.put
import org.sheprd.remote.data.FleetController
import org.sheprd.remote.data.MachineLinkState
import org.sheprd.remote.data.MachineState
import org.sheprd.remote.net.*
import org.sheprd.remote.ui.design.*
import org.sheprd.remote.ui.navigation.PushStackHost

@Composable
internal fun McpSettingsPage(
    fleet: FleetController,
    machines: List<MachineState>,
    path: String,
    navigate: (String) -> Unit,
) {
    val context = LocalContext.current
    val preferences = remember { context.getSharedPreferences("mcp-selection", Context.MODE_PRIVATE) }
    var device by rememberSaveable { mutableStateOf(preferences.getString("device", null) ?: machines.singleOrNull()?.computer?.device) }
    var choosing by rememberSaveable { mutableStateOf(false) }
    val selections = rememberSaveableStateHolder()
    val machine = machines.find { it.computer.device == device }
    if (machine == null || choosing) {
        Column(Modifier.verticalScroll(rememberScrollState()).padding(16.dp)) {
            SettingsSectionHeader("Choose a paired computer")
            if (machines.isEmpty()) Text("No paired computers")
            machines.forEachIndexed { i, item ->
                SettingsChoiceRow(item.computer.name, item.presentedStatus.name.lowercase(), item.computer.device == device,
                    settingsPositionFor(i, machines.size)) {
                    device = item.computer.device
                    preferences.edit().putString("device", device).apply()
                    choosing = false
                    navigate("home")
                }
            }
        }
        return
    }
    selections.SaveableStateProvider(machine.computer.device) {
        val scope = rememberCoroutineScope()
        val pending = rememberSaveable { mutableStateOf<String?>(null) }
        val session = remember(fleet, machine.computer.device) {
            McpSession(fleet, scope, machine.computer.device, machine.computer.name, pending)
        }
        val online = machine.status == MachineLinkState.ONLINE
        LaunchedEffect(online) {
            session.online = online
            if (online) session.refresh()
        }
        LaunchedEffect(session.pending, online) {
            while (session.pending != null && online) {
                delay(3000)
                if (session.problem == null) session.check()
            }
        }
        val stack = path.split('/').runningReduce { a, b -> "$a/$b" }
        PushStackHost(stack, { navigate(path.substringBeforeLast('/')) }, rememberSaveableStateHolder(),
            stateKey = { it }, modifier = Modifier.fillMaxSize(), label = "mcp_settings") { route ->
            val scroll = rememberScrollState()
            LaunchedEffect(session.busy) {
                if (session.busy != null && session.busy != "Checking review" && session.busy != "Reading servers") {
                    scroll.scrollTo(0)
                }
            }
            Column(Modifier.fillMaxSize().imePadding().verticalScroll(scroll).padding(16.dp),
                verticalArrangement = Arrangement.spacedBy(4.dp)) {
                SettingsNavRow(Icons.Rounded.Computer, SettingsAccents.Fleet, session.name,
                    if (online) "Paired · Online" else "Offline · Last known settings",
                    SettingsItemPosition.SINGLE, { if (session.busy == null) choosing = true })
                Feedback(session)
                val row = session.servers.find { it.id == route.split('/').getOrNull(1) }
                val data = session.data
                when {
                    route == "home" -> Home(session) { navigate("home/$it") }
                    route.endsWith("/access") && data != null && row != null ->
                        McpAccessEditor(session, data, row)
                    route.startsWith("home/new:") && data != null ->
                        McpSetup(session, data, route.substringAfter("new:")) { navigate("home") }
                    row != null -> Detail(session, row) { navigate("$route/access") }
                    else -> Text("Refresh the server list on this computer.")
                }
            }
        }
        session.dialog?.let { dialog ->
            AlertDialog(onDismissRequest = { session.dialog = null },
                title = { Text(dialog.title) }, text = { Text(dialog.detail) },
                dismissButton = { TextButton(onClick = { session.dialog = null }) { Text("Cancel") } },
                confirmButton = {
                    TextButton(onClick = { session.dialog = null; dialog.perform() }, enabled = !session.locked) {
                        Text(dialog.action, color = if (dialog.danger) MaterialTheme.colorScheme.error else MaterialTheme.colorScheme.primary)
                    }
                })
        }
    }
}

@Composable
private fun Feedback(session: McpSession) {
    session.busy?.let { title ->
        var seconds by remember(title) { mutableIntStateOf(0) }
        LaunchedEffect(title) { while (true) { delay(1000); seconds++ } }
        LinearProgressIndicator(Modifier.fillMaxWidth())
        Text("$title · ${seconds}s")
    }
    session.problem?.let { Text(it, color = MaterialTheme.colorScheme.error) }
    session.message?.let { Text(it) }
    if (session.pending != null) {
        Text(when (session.stage) {
            "browser" -> "Finish sign-in in the browser on ${session.name}."
            "working" -> "Applying on ${session.name}…"
            else -> "Open Settings → MCP on ${session.name} and choose Refresh to review. Requests expire in 10 minutes."
        })
        if (session.stage == "pending") TextButton(onClick = { session.check(true) }, enabled = session.online && session.busy == null) {
            Text("Cancel request")
        }
    }
    TextButton(onClick = { if (session.pending == null) session.refresh() else session.check() },
        enabled = session.busy == null && session.online) { Text("Refresh") }
}

@Composable
private fun Home(session: McpSession, navigateTo: (String) -> Unit) {
    val data = session.data
    var tab by rememberSaveable { mutableIntStateOf(0) }
    if (data != null) {
        SettingsSectionHeader(if (data.online) "Gateway online" else "Gateway unavailable",
            trailing = "${data.inventory.sumOf { it.tools.size }} cached tools")
        if (!data.online) Text("Start or update the gateway on ${session.name} to add servers and manage access.")
        SingleChoiceSegmentedButtonRow(Modifier.fillMaxWidth()) {
            listOf("Servers", "Discover", "Agent tools").forEachIndexed { index, label ->
                SegmentedButton(selected = tab == index, onClick = { tab = index },
                    shape = SegmentedButtonDefaults.itemShape(index, 3)) { Text(label) }
            }
        }
        if (tab == 1) { McpDiscover(session, data, navigateTo); return }
        if (tab == 2) { AgentTools(data, navigateTo); return }
    } else if (session.legacy) {
        Text("Basic controls only. Update this computer to manage access and discover servers.")
    }
    var query by rememberSaveable { mutableStateOf("") }
    var attention by rememberSaveable { mutableStateOf(false) }
    SearchField(query, { query = it }, "Search installed servers")
    FilterChip(attention, { attention = !attention }, { Text("Needs attention") })
    val rows = session.servers.filter { (!attention || it.attention) && it.name.contains(query, true) }
    SettingsSectionHeader("Installed servers", trailing = rows.size.toString())
    if (rows.isEmpty() && (data != null || session.legacy)) {
        Text(if (session.servers.isEmpty()) "No servers on ${session.name}" else "No matching servers")
    }
    rows.forEachIndexed { i, item ->
        SettingsNavRow(Icons.Rounded.Code, SettingsAccents.Fleet, item.name,
            (data?.connection(item) ?: item.status) + if (item.shared) " · Fleet" else " · Local", settingsPositionFor(i, rows.size), { navigateTo(item.id) })
    }
    if (data != null) {
        SettingsSectionHeader("Fleet sync", trailing = if (data.sync) "On" else "Off")
        if (session.supports("sync")) {
            TextButton(enabled = !session.locked, onClick = {
                session.dialog = McpSession.Confirmation("Change sync on ${session.name}?",
                    "Shared edits can reach other computers. Pausing retains existing copies.", "Request review", false) {
                    session.submit(mcpRequest("sync") { put("revision", data.sync_revision); put("enabled", !data.sync) })
                }
            }) { Text(if (data.sync) "Pause fleet sync…" else "Turn on fleet sync…") }
        }
    }
}

@Composable
private fun AgentTools(data: McpOverview, navigateTo: (String) -> Unit) {
    var agent by rememberSaveable { mutableStateOf("codex") }
    var folder by rememberSaveable { mutableStateOf("") }
    Selector("Agent", data.agents, agent) { agent = it }
    Selector("Workspace folder", mapOf("" to "Other and future folders") + data.folders, folder) { folder = it }
    if (agent in data.unsupported) { Text("Native Pi has no MCP support. Saved choices are preserved."); return }
    if (folder.isNotEmpty() && folder !in data.folders) { Text("Choose a folder to inspect available tools."); return }
    data.servers.forEachIndexed { i, row ->
        val tools = data.tools(row, agent, folder)
        val reason = when {
            !row.enabled || row.attention -> row.status
            row.agents.isNotEmpty() && agent !in row.agents -> "Agent excluded"
            row.policy?.allows(folder) == false -> "Folder excluded"
            else -> "No cached tools for this selection"
        }
        SettingsNavRow(Icons.Rounded.Code, SettingsAccents.Fleet, row.name,
            if (tools.isEmpty()) reason else "${tools.size} cached tools", settingsPositionFor(i, data.servers.size), { navigateTo(row.id) })
        if (tools.isNotEmpty()) Text(tools.joinToString("\n"))
    }
    if (data.inventory.any { it.partial }) Text("Some tool lists were shortened.")
    Text("Cached tools only. ACP support depends on the adapter. Running clients may need a refresh.")
}

@Composable
private fun Selector(label: String, options: Map<String, String>, value: String, choose: (String) -> Unit) {
    var expanded by remember { mutableStateOf(false) }
    Box {
        OutlinedButton(onClick = { expanded = true }) { Text("$label · " + (options[value] ?: "Choose")) }
        DropdownMenu(expanded, { expanded = false }) {
            options.forEach { (key, title) ->
                DropdownMenuItem(text = { Text(title) }, onClick = { expanded = false; choose(key) })
            }
        }
    }
}

@Composable
private fun Detail(s: McpSession, row: McpServer, access: () -> Unit) {
    val target = "${row.name} on ${s.name}"
    val reach = if (row.shared) "Shared changes can sync to other computers and require approval again." else "Only this computer will change."
    fun review(action: String) = s.submit(mcpRequest("review", row) { put("action", action) })
    SettingsSectionHeader(row.name, trailing = if (row.shared) "Fleet" else "Local")
    Text(s.data?.connection(row) ?: row.status)
    if (row.auth == "oauth" && row.home != null) Text("Sign-in home · ${row.home}")
    if (row.peers.isNotEmpty()) Text("Recently connected on " + row.peers.joinToString())
    if (!row.approved) {
        Text("Check the target and arguments in Settings → MCP on ${s.name}.")
        if (s.supports("approve")) Button(onClick = { review("approve") }, enabled = !s.locked) { Text("Request computer review") }
        return
    }
    SettingsSwitchRow(Icons.Rounded.Code, SettingsAccents.Fleet, "Enabled", reach, row.enabled,
        SettingsItemPosition.SINGLE, onCheckedChange = { value ->
            val verb = if (value) "Enable" else "Disable"
            s.dialog = McpSession.Confirmation("$verb $target?", reach, verb, !value) { s.change(row, value) }
        }, enabled = !s.locked && s.supports("enable") && !(row.shared && !row.enabled && s.data?.sync == false))
    if (row.auth == "oauth" && s.supports("login")) {
        Button(onClick = { review("login") }, enabled = !s.locked) {
            Text(if (row.borrowed) "Request sign-in transfer" else "Sign in on ${s.name}")
        }
    } else if (row.needsAuth) Text("Enter credentials in Settings → MCP on ${s.name}. Model accounts are separate.")
    if (row.enabled && s.supports("test")) {
        TextButton(enabled = !s.locked, onClick = {
            s.dialog = McpSession.Confirmation("Test $target?", "This can launch the approved executable in the home folder.", "Test", false) {
                s.submit(mcpRequest("test", row))
            }
        }) { Text("Test connection…") }
    }
    if (row.enabled && s.supports("reconnect")) {
        TextButton(enabled = !s.locked, onClick = {
            s.dialog = McpSession.Confirmation("Reconnect $target?",
                "Closes idle sessions across agents and tests a fresh connection in your home folder. Try again later if a tool is running.", "Reconnect", false) {
                s.submit(mcpRequest("reconnect", row))
            }
        }) { Text("Reconnect…") }
    }
    if (s.supports("access")) {
        TextButton(enabled = !s.locked, onClick = access) { Text("Agents, tools & workspaces") }
    }
    if (!row.shared && s.supports("share")) {
        TextButton(enabled = !s.locked, onClick = { review("share") }) { Text("Request fleet sharing") }
    }
    if (row.needsAuth && row.signed == true && s.supports("forget")) {
        TextButton(enabled = !s.locked, onClick = {
            s.dialog = McpSession.Confirmation("Sign out of $target?",
                "Clear local credentials and stop commands with secrets. Borrowers lose approval. Issued grants may last until expiry.", "Sign out", true) {
                s.change(row, null)
            }
        }) { Text("Sign out…", color = MaterialTheme.colorScheme.error) }
    }
    if (s.supports("remove")) {
        TextButton(enabled = !s.locked, onClick = {
            s.dialog = McpSession.Confirmation("Remove $target?",
                "$reach Each computer applying the removal clears its credentials.", "Remove server", true) {
                s.submit(mcpRequest("remove", row))
            }
        }) { Text("Remove server…", color = MaterialTheme.colorScheme.error) }
    }
}
