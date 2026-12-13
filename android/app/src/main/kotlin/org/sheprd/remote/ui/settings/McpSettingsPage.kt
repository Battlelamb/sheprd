package org.sheprd.remote.ui.settings

import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.rounded.Code
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Modifier
import androidx.compose.ui.unit.dp
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.launch
import org.sheprd.remote.data.FleetController
import org.sheprd.remote.data.MachineState
import org.sheprd.remote.net.McpServer
import org.sheprd.remote.ui.design.SettingsSectionHeader
import org.sheprd.remote.ui.design.SettingsSwitchRow
import org.sheprd.remote.ui.design.settingsPositionFor

@Composable
internal fun McpSettingsPage(fleet: FleetController, machines: List<MachineState>) {
    LazyColumn(
        modifier = Modifier.fillMaxSize(),
        contentPadding = PaddingValues(horizontal = 16.dp, vertical = 8.dp),
        verticalArrangement = Arrangement.spacedBy(2.dp),
    ) {
        if (machines.isEmpty()) item { Text("No paired computers") }
        items(machines, key = { it.computer.device }) { machine ->
            val device = machine.computer.device
            var servers by remember { mutableStateOf(emptyList<McpServer>()) }
            var pending by remember { mutableStateOf(false) }
            var problem by remember { mutableStateOf<String?>(null) }
            var confirm by remember { mutableStateOf<McpServer?>(null) }
            val scope = rememberCoroutineScope()
            fun update(row: McpServer? = null, enabled: Boolean? = null) {
                if (pending) return
                pending = true
                problem = null
                scope.launch {
                    try {
                        val (client, bearer) = fleet.sessionFor(device)
                        servers = if (row == null) client.mcpServers(bearer) else client.changeMcp(bearer, row, enabled)
                    } catch (e: CancellationException) {
                        throw e
                    } catch (_: Exception) {
                        problem = "Could not update MCP servers. Check this computer’s connection and version."
                    } finally {
                        pending = false
                    }
                }
            }
            LaunchedEffect(device) { update() }
            Column {
                SettingsSectionHeader(title = machine.computer.name)
                servers.forEachIndexed { index, row ->
                    val status = when {
                        !row.approved -> "Approve on the computer"
                        row.signed -> "Signed in"
                        row.authentication -> "Sign-in required"
                        else -> null
                    }
                    SettingsSwitchRow(
                        icon = Icons.Rounded.Code,
                        tint = SettingsAccents.Fleet,
                        title = row.name,
                        subtitle = listOfNotNull(status, "Shared with fleet".takeIf { row.shared }).joinToString(" · "),
                        checked = row.enabled,
                        enabled = !pending && row.approved,
                        position = settingsPositionFor(index, servers.size),
                        onCheckedChange = { update(row, it) },
                    )
                    if (row.signed && row.approved) {
                        TextButton(onClick = { confirm = row }, enabled = !pending) { Text("Sign out of ${row.name}") }
                    }
                }
                problem?.let { Text(it, color = MaterialTheme.colorScheme.error) }
                if (pending) Text("Updating servers…") else {
                    if (problem == null && servers.isEmpty()) Text("No servers")
                    TextButton(onClick = { update() }) { Text("Refresh") }
                }
            }
            confirm?.let { row ->
                AlertDialog(
                    onDismissRequest = { confirm = null },
                    title = { Text("Sign out of ${row.name} on this computer?") },
                    confirmButton = { TextButton(onClick = { confirm = null; update(row) }) { Text("Sign out") } },
                    dismissButton = { TextButton(onClick = { confirm = null }) { Text("Cancel") } },
                )
            }
        }
        item { Text("Add servers, approve commands and sign in on the computer in Settings → MCP.") }
    }
}
