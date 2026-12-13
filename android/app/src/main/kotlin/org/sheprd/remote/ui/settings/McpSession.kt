package org.sheprd.remote.ui.settings

import androidx.compose.runtime.*
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.launch
import kotlinx.serialization.json.*
import org.sheprd.remote.data.FleetController
import org.sheprd.remote.net.*

internal class McpSession(
    private val fleet: FleetController,
    private val scope: CoroutineScope,
    val device: String,
    val name: String,
    private val operation: MutableState<String?>,
) {
    var data by mutableStateOf<McpOverview?>(null)
        private set
    private var basic by mutableStateOf<List<McpServer>?>(null)
    val legacy get() = basic != null
    val servers get() = data?.servers ?: basic.orEmpty()
    var candidates by mutableStateOf<List<McpImport>?>(null)
        private set
    var stage by mutableStateOf("pending")
        private set
    var pending by operation
        private set
    var message by mutableStateOf<String?>(null)
    var problem by mutableStateOf<String?>(null)
        private set
    var busy by mutableStateOf<String?>(null)
        private set
    var online by mutableStateOf(false)
    val locked get() = busy != null || pending != null || problem != null || !online
    var dialog by mutableStateOf<Confirmation?>(null)
    data class Confirmation(val title: String, val detail: String, val action: String, val danger: Boolean, val perform: () -> Unit)

    fun supports(feature: String) = data?.features?.contains(feature) ?: (legacy && feature in listOf("enable", "forget"))

    private fun run(title: String, block: suspend (RemoteClient, String) -> Unit) {
        if (busy != null || !online) return
        busy = title
        problem = null
        message = null
        scope.launch {
            try {
                val (client, token) = fleet.sessionFor(device)
                block(client, token)
            } catch (e: CancellationException) {
                throw e
            } catch (e: RemoteStatusException) {
                problem = if (e.statusCode == 404) "MCP unavailable. Check the Sheprd version on $name."
                    else (e.message ?: "Request refused.") + " Refresh before trying again."
            } catch (_: Exception) {
                problem = "Couldn’t confirm the result on $name. Refresh before trying again."
            } finally {
                busy = null
            }
        }
    }

    private suspend fun load(client: RemoteClient, token: String) {
        try {
            val snapshot = client.mcpOverview(token)
            if (snapshot.schema != 1) throw RemoteStatusException(404, "Unsupported MCP schema")
            data = snapshot
            pending = snapshot.pending?.id
            stage = snapshot.pending?.stage ?: "pending"
            basic = null
        } catch (e: RemoteStatusException) {
            if (e.statusCode != 404) throw e
            basic = client.mcpServers(token)
            data = null
            pending = null
        }
    }

    fun refresh() = run("Reading servers", ::load)

    fun discover() {
        if (!locked && supports("import")) run("Reading Claude and Codex configurations") { client, token ->
            candidates = client.mcpImports(token)
        }
    }

    fun change(row: McpServer, enabled: Boolean?) {
        if (locked || !row.approved) return
        if (legacy) {
            run("Updating " + row.name) { client, token -> basic = client.changeMcp(token, row, enabled) }
        } else {
            submit(if (enabled == null) mcpRequest("forget", row) else mcpRequest("set", row) { put("enabled", enabled) })
        }
    }

    fun submit(request: JsonObject) {
        if (locked) return
        val title = if (request["op"]?.jsonPrimitive?.content == "test") "Connecting and listing tools" else "Sending to $name"
        run(title) { client, token -> receive(client, token, client.manageMcp(token, request)) }
    }

    fun check(cancel: Boolean = false) {
        val id = pending ?: return
        run(if (cancel) "Cancelling request" else "Checking review") { client, token ->
            val answer = try {
                client.manageMcp(token, mcpRequest("status") { put("id", id); put("cancel", cancel) })
            } catch (e: RemoteStatusException) {
                if (e.statusCode == 400) pending = null
                throw e
            }
            receive(client, token, answer)
        }
    }

    private suspend fun receive(client: RemoteClient, token: String, answer: McpReceipt) {
        stage = answer.stage
        if (stage in listOf("pending", "working", "browser")) {
            pending = answer.id
            return
        }
        pending = null
        message = when (stage) {
            "completed" -> answer.count?.let { "Connection successful · $it tools" } ?: "Saved on $name"
            "declined" -> "Request declined on $name"
            "cancelled" -> "Request cancelled"
            else -> "Request failed. Check Settings → MCP on $name."
        }
        load(client, token)
    }
}
