package org.sheprd.remote.ui.settings

import android.content.ClipboardManager
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.rounded.Code
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.lifecycle.ViewModel
import androidx.lifecycle.viewmodel.compose.viewModel
import kotlinx.serialization.json.*
import org.sheprd.remote.net.*
import org.sheprd.remote.ui.design.*

@Composable
internal fun McpDiscover(session: McpSession, data: McpOverview, navigateTo: (String) -> Unit) {
    var query by rememberSaveable { mutableStateOf("") }
    var hide by rememberSaveable { mutableStateOf(false) }
    var selected by remember { mutableStateOf(emptySet<String>()) }
    var source by rememberSaveable { mutableStateOf("All") }
    SearchField(query, { query = it }, "Search catalogue")
    FilterChip(hide, { hide = !hide }, { Text("Hide installed") })
    SettingsSectionHeader("Recommended")
    data.catalogue.filter { it.name.contains(query, true) || it.url.contains(query, true) }.forEach { preset ->
        val installed = data.servers.find { it.id == preset.installed }
        if (installed != null && hide) return@forEach
        if (installed != null || session.supports("add")) {
            SettingsNavRow(Icons.Rounded.Code, SettingsAccents.Fleet, preset.name,
                if (installed != null) "Added" else "HTTP · OAuth", SettingsItemPosition.SINGLE,
                { navigateTo(installed?.id ?: "new:" + preset.name) })
        }
    }
    if (session.supports("add")) {
        SettingsSectionHeader("Add your own")
        listOf("From URL" to "url", "From command" to "command", "Paste configuration" to "paste")
            .forEachIndexed { i, (label, key) ->
                SettingsNavRow(Icons.Rounded.Code, SettingsAccents.Fleet, label,
                    "Review on " + session.name, settingsPositionFor(i, 3), { navigateTo("new:$key") })
            }
    }
    if (session.supports("import")) {
        SettingsSectionHeader("Import from agents")
        TextButton(enabled = !session.locked, onClick = { selected = emptySet(); session.discover() }) {
            Text("Find Claude and Codex servers")
        }
        session.candidates?.let { candidates ->
            if (candidates.isEmpty()) Text("No compatible entries found")
            SingleChoiceSegmentedButtonRow(Modifier.fillMaxWidth()) {
                listOf("All", "Claude", "Codex").forEachIndexed { index, label ->
                    SegmentedButton(selected = label == source, onClick = { source = label },
                        shape = SegmentedButtonDefaults.itemShape(index, 3)) { Text(label) }
                }
            }
            val visible = candidates.filter { source == "All" || it.source == source }
            visible.forEachIndexed { i, item ->
                SettingsSwitchRow(Icons.Rounded.Code, SettingsAccents.Fleet, item.name,
                    item.source + if (item.command) " · Command" else " · HTTP",
                    item.id in selected, settingsPositionFor(i, visible.size), {
                        selected = if (it) selected + item.id else selected - item.id
                    })
            }
            if (selected.isNotEmpty()) {
                val access = remember { Access(null, data) }
                Text("${selected.size} selected across sources")
                AccessFields(data, access)
                Button(enabled = selected.size <= 8 && !session.locked && access.valid, onClick = {
                    session.submit(mcpRequest("import") {
                        put("ids", selected.mcpArray())
                        access.lists(this)
                        put("policy", access.policy())
                    })
                }) { Text("Request review of ${selected.size} servers") }
            }
        }
        Text("Import up to eight at a time. Entries with headers or environment values are skipped. Original files stay unchanged. Check for duplicates after testing.")
    }
}

@Composable
internal fun McpSetup(s: McpSession, data: McpOverview, source: String, done: () -> Unit) {
    val context = LocalContext.current
    var issue by remember { mutableStateOf<String?>(null) }
    val drafts: McpDraftStore = viewModel { McpDraftStore() }
    var draft by remember(s.device, source) {
        val preset = data.catalogue.find { it.name == source }
        drafts.draft(s.device, source) { if (source == "paste") null else McpDraft(
            name = preset?.name?.lowercase().orEmpty(), target = preset?.url.orEmpty(), command = source == "command",
        ) }
    }
    LaunchedEffect(data.servers) {
        val requested = drafts.submitted
        if (requested != null && data.servers.any { it.name == requested }) {
            drafts.clearDraft()
            done()
        }
    }
    issue?.let { Text(it, color = MaterialTheme.colorScheme.error) }
    val form = draft
    if (form == null) {
        Text("Paste one server in mcpServers or mcp_servers JSON. Header and environment values are discarded locally.")
        Button(onClick = {
            val text = context.getSystemService(ClipboardManager::class.java)?.primaryClip
                ?.takeIf { it.itemCount == 1 }?.getItemAt(0)?.text
            draft = runCatching { McpDraft.parse(requireNotNull(text).toString()) }.getOrNull()
            issue = if (draft == null) "Invalid or sensitive configuration. Check the public target and non-secret arguments." else null
        }) { Text("Paste configuration") }
        return
    }
    if (form.redacted) Text("Only the target, name and arguments were kept. Re-enter authentication on the computer.")
    SettingsSectionHeader(if (form.command) "Local command" else "Streamable HTTP")
    FilledField(form.name, { draft = form.copy(name = it) }, "Server name", Modifier.fillMaxWidth())
    FilledField(form.target, { draft = form.copy(target = it) }, if (form.command) "Executable" else "HTTPS URL", Modifier.fillMaxWidth())
    if (form.command) {
        Text("Arguments as a JSON array")
        FilledField(form.args, { draft = form.copy(args = it) }, "[]", Modifier.fillMaxWidth())
        FilledField(form.variables, { draft = form.copy(variables = it) }, "Secret variable names, comma separated", Modifier.fillMaxWidth())
        SettingsSwitchRow(Icons.Rounded.Code, SettingsAccents.Fleet, "Run in chat folder",
            "Use an absolute executable path when passing secrets.", form.workspace, SettingsItemPosition.SINGLE,
            { draft = form.copy(workspace = it) })
    } else {
        SettingsSectionHeader("Authentication")
        listOf("OAuth" to "oauth", "Bearer token" to "bearer", "Custom header" to "header", "None" to "none")
            .forEachIndexed { i, (label, auth) ->
                SettingsChoiceRow(label, selected = form.auth == auth, position = settingsPositionFor(i, 4)) {
                    draft = form.copy(auth = auth)
                }
            }
        if (form.auth == "header") FilledField(form.header, { draft = form.copy(header = it) }, "X- header name only", Modifier.fillMaxWidth())
        if (form.auth == "oauth") FilledField(form.clientId, { draft = form.copy(clientId = it) }, "Public client ID, optional", Modifier.fillMaxWidth())
    }
    Text("Never include secrets in a target or arguments. Enter values only on ${s.name}.")
    val access = remember(s.device, source) { drafts.permissions(null, data) }
    AccessFields(data, access)
    Button(enabled = !s.locked && access.valid, onClick = {
        val server = runCatching { form.validated() }.getOrNull()
        if (server == null) {
            issue = "Check the name, public URL or executable, arguments and authentication."
        } else {
            issue = null
            val request = mcpRequest("add") {
                put("server", buildJsonObject { server.forEach { (key, value) -> put(key, value) }; access.lists(this) })
                put("policy", access.policy())
            }
            s.dialog = McpSession.Confirmation("Add ${form.name} on ${s.name}?",
                "Check the non-secret target and arguments. Approval enables this server locally.",
                "Request review", false) { drafts.submitted = form.name; s.submit(request) }
        }
    }) { Text("Review server…") }
    TextButton(enabled = !s.locked, onClick = { drafts.clearDraft(); done() }) { Text("Discard draft") }
}

// Keep at most one draft through rotation. No form text is written to a Bundle.
private class McpDraftStore : ViewModel() {
    var submitted: String? = null
    fun clearDraft() {
        form = null
        access = null
        submitted = null
    }
    private var key: Pair<String, String>? = null
    private var form: MutableState<McpDraft?>? = null
    private var access: Access? = null

    private fun select(device: String, route: String) {
        if (key != (device to route)) {
            key = device to route
            clearDraft()
        }
    }

    fun draft(device: String, source: String, initial: () -> McpDraft?): MutableState<McpDraft?> {
        select(device, "new:$source")
        return form ?: mutableStateOf(initial()).also { form = it }
    }

    fun editor(device: String, row: McpServer, data: McpOverview): Access {
        select(device, row.id)
        if (access?.original?.revision != row.revision) access = null
        return permissions(row, data)
    }

    fun permissions(row: McpServer?, data: McpOverview) =
        access ?: Access(row, data).also { access = it }
}

private class Access(val original: McpServer?, val snapshot: McpOverview) {
    var allAgents by mutableStateOf(original?.agents.isNullOrEmpty())
    var agents by mutableStateOf(original?.agents.orEmpty().toSet())
    var allTools by mutableStateOf(original?.tools.isNullOrEmpty())
    var tools by mutableStateOf(original?.tools.orEmpty().toSet())
    var extra by mutableStateOf("")
    var future by mutableStateOf(original?.policy?.future ?: true)
    var separate by mutableStateOf(original?.policy?.separate ?: false)
    var folders by mutableStateOf(original?.policy?.folders.orEmpty() +
        snapshot.folders.keys.associateWith { original?.policy?.allows(it) ?: true })
    val known = (tools + snapshot.inventory.filter { it.revision == original?.revision }.flatMap { it.tools }
        .map { it.removePrefix(original?.name.orEmpty() + "__") }).sorted()
    private val chosen get() = tools + extra.split(',').map { it.trim() }.filter { it.isNotBlank() }
    val valid get() = (allAgents || agents.isNotEmpty()) && (allTools || chosen.isNotEmpty())
    fun lists(body: JsonObjectBuilder) {
        body.put("agents", (if (allAgents) emptySet() else agents).mcpArray())
        body.put("tools", (if (allTools) emptySet() else chosen).mcpArray())
    }
    fun policy() = buildJsonObject {
        put("future", future)
        put("separate", separate)
        put("folders", buildJsonObject { folders.forEach { (id, allow) -> put(id, allow) } })
    }
}

@Composable
private fun AccessFields(data: McpOverview, access: Access) {
    SettingsSectionHeader("Agents")
    SettingsSwitchRow(Icons.Rounded.Code, SettingsAccents.Fleet, "All compatible agents",
        "Native Pi is unsupported. ACP support depends on the adapter.", access.allAgents, SettingsItemPosition.SINGLE,
        { access.allAgents = it })
    if (!access.allAgents) {
        val agents = (data.agents.keys + access.original?.agents.orEmpty()).sorted()
        agents.forEachIndexed { i, id ->
            SettingsSwitchRow(Icons.Rounded.Code, SettingsAccents.Fleet, data.agents[id] ?: id, null,
                id in access.agents, settingsPositionFor(i, agents.size),
                { access.agents = if (it) access.agents + id else access.agents - id })
        }
    }
    SettingsSectionHeader("Tools")
    SettingsSwitchRow(Icons.Rounded.Code, SettingsAccents.Fleet, "All tools", null, access.allTools,
        SettingsItemPosition.SINGLE, { access.allTools = it })
    if (!access.allTools) {
        access.known.forEachIndexed { i, name ->
            SettingsSwitchRow(Icons.Rounded.Code, SettingsAccents.Fleet, name, null,
                name in access.tools, settingsPositionFor(i, access.known.size),
                { access.tools = if (it) access.tools + name else access.tools - name })
        }
        FilledField(access.extra, { access.extra = it }, "Other tool names, comma separated", Modifier.fillMaxWidth())
    }
    SettingsSectionHeader("Workspace folders on this computer")
    access.snapshot.folders.entries.forEachIndexed { i, (id, label) ->
        SettingsSwitchRow(Icons.Rounded.Code, SettingsAccents.Fleet, label, null, access.folders[id] == true,
            settingsPositionFor(i, access.snapshot.folders.size), { access.folders = access.folders + (id to it) })
    }
    SettingsSwitchRow(Icons.Rounded.Code, SettingsAccents.Fleet, "Allow other and future folders",
        "Chats in the same working folder share a rule.", access.future, SettingsItemPosition.SINGLE,
        { access.future = it })
    SettingsSwitchRow(Icons.Rounded.Code, SettingsAccents.Fleet, "Share server process across agents",
        "Process reuse is independent of folder access.", !access.separate, SettingsItemPosition.SINGLE,
        { access.separate = !it })
}

@Composable
internal fun McpAccessEditor(s: McpSession, data: McpOverview, row: McpServer) {
    val drafts: McpDraftStore = viewModel { McpDraftStore() }
    val access = remember(s.device, row.id) { drafts.editor(s.device, row, data) }
    AccessFields(data, access)
    Text("New and restored chats use the saved rules. Connected clients can refresh tools. Start a new chat or switch agents if the gateway was absent.")
    Button(enabled = !s.locked && access.valid && access.original?.revision == row.revision, onClick = {
        val request = mcpRequest("access", row) { access.lists(this); put("policy", access.policy()) }
        s.dialog = McpSession.Confirmation("Save access for ${row.name} on ${s.name}?",
            "Broader access requires computer review. Shared agent and tool filters can sync across the fleet.",
            "Save access", false) { s.submit(request) }
    }) { Text("Review changes…") }
    if (access.original?.revision != row.revision) Text("Settings changed. Reopen this page to review the current access.")
}
