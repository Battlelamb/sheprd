package org.sheprd.remote.net

import kotlinx.serialization.Serializable
import kotlinx.serialization.json.*

@Serializable
data class McpPolicy(val folders: Map<String, Boolean>, val future: Boolean, val separate: Boolean) {
    fun allows(folder: String) = folders[folder] ?: future
}

@Serializable
data class McpServer(
    val id: String,
    val name: String,
    val approved: Boolean,
    val enabled: Boolean,
    val shared: Boolean,
    val signed: Boolean?,
    val version: String? = null,
    val authentication: Boolean? = null,
    val revision: String? = null,
    val auth: String? = null,
    val borrowed: Boolean = false,
    val home: String? = null,
    val peers: List<String> = emptyList(),
    val agents: List<String> = emptyList(),
    val tools: List<String> = emptyList(),
    val policy: McpPolicy? = null,
    val command: Boolean = false,
) {
    val needsAuth get() = authentication ?: (auth != "none")
    val attention get() = !approved || (enabled && needsAuth && signed != true)
    val status get() = when {
        !approved -> "Review on computer"
        !enabled -> "Disabled"
        !needsAuth -> "Enabled"
        signed == null -> "Unlock credential store"
        signed -> "Signed in"
        borrowed -> "Waiting for " + (home ?: "sign-in home")
        shared && version != null -> "Check sign-in on computer"
        else -> "Sign-in required"
    }
}

@Serializable
data class McpInventory(
    val revision: String, val folder: String?, val agent: String, val tools: List<String>, val partial: Boolean,
)

@Serializable
data class McpPreset(val name: String, val url: String, val installed: String? = null)

@Serializable
data class McpImport(val id: String, val source: String, val name: String, val command: Boolean)

@Serializable
data class McpReceipt(val stage: String, val id: String?, val count: Int?)

@Serializable
data class McpOverview(
    val schema: Int, val online: Boolean, val sync: Boolean, val sync_revision: String,
    val features: List<String>, val folders: Map<String, String>, val agents: Map<String, String>,
    val unsupported: List<String>, val catalogue: List<McpPreset>, val servers: List<McpServer>,
    val inventory: List<McpInventory>,
    val pending: McpReceipt? = null,
) {
    fun connection(row: McpServer): String {
        if (!online || row.attention || !row.enabled) return row.status
        val sessions = inventory.filter { it.revision == row.revision }
        if (sessions.isEmpty()) return row.status + " · No cached session"
        val count = sessions.flatMap { it.tools }.distinct().size
        val suffix = if (sessions.any { it.partial }) "+" else ""
        return row.status + " · $count$suffix cached tools"
    }

    fun tools(row: McpServer, agent: String, folder: String): List<String> {
        if (!online || row.attention || !row.enabled || agent in unsupported ||
            row.policy?.allows(folder) != true || (row.agents.isNotEmpty() && agent !in row.agents)
        ) return emptyList()
        return inventory.filter {
            it.revision == row.revision && (it.agent.isEmpty() || it.agent == agent) &&
                (it.folder == null || it.folder == folder)
        }.flatMap { it.tools }.distinct().sorted()
    }
}

internal fun mcpRequest(op: String, row: McpServer? = null, body: JsonObjectBuilder.() -> Unit = {}) =
    buildJsonObject {
        put("op", op)
        if (row != null) {
            put("id", row.id)
            put("revision", row.revision)
        }
        body()
    }

internal fun Iterable<String>.mcpArray() = JsonArray(map { JsonPrimitive(it) })

internal data class McpDraft(
    val name: String = "",
    val target: String = "",
    val command: Boolean = false,
    val args: String = "[]",
    val auth: String = "oauth",
    val header: String = "",
    val clientId: String = "",
    val variables: String = "",
    val workspace: Boolean = false,
    val redacted: Boolean = false,
) {
    fun validated(): JsonObject {
        require(name.matches(Regex("[A-Za-z0-9_-]{1,64}")) && "__" !in name && !name.endsWith('_'))
        require(target.isNotBlank())
        val arguments = if (command) Json.decodeFromString<List<String>>(args) else emptyList()
        val forbidden = listOf("bearer ", "authorization:", "--token", "--api-key", "--password", "secret=", "token=", "api_key=", "password=")
        val identifier = Regex("[A-Za-z0-9_-]{1,64}")
        val names = variables.split(',').map { it.trim() }.filter { it.isNotEmpty() }
        require(names.size <= 64 && names.all { identifier.matches(it) })
        require(!command || names.isEmpty() || target.startsWith("/") || Regex("""^[A-Za-z]:[\\/]""").containsMatchIn(target))
        require(arguments.size <= 128 && (arguments + target + clientId).all {
            it.toByteArray().size <= 2048 && it.none(Char::isISOControl)
        })
        require((arguments + target + clientId).none { value -> forbidden.any { value.contains(it, ignoreCase = true) } })
        return buildJsonObject {
            put("name", name)
            if (command) {
                put("command", target)
                put("args", arguments.mcpArray())
                put("workspace", workspace)
                put("secret_env", names.mcpArray())
            } else {
                val url = java.net.URI(target)
                require(url.host != null && (url.scheme == "https" ||
                    (url.scheme == "http" && url.host in listOf("localhost", "127.0.0.1", "[::1]"))))
                require(url.userInfo == null && url.query == null && url.fragment == null)
                put("url", target)
                put("auth", auth)
                if (auth == "header") {
                    require(header.startsWith("X-", ignoreCase = true) && identifier.matches(header))
                    put("header", header)
                }
                if (auth == "oauth" && clientId.isNotEmpty()) put("client_id", clientId)
            }
        }
    }

    companion object {
        /** Copy only reviewed transport fields. Never retain the supplied document. */
        fun parse(text: String): McpDraft {
            require(text.length <= 32768 && text.toByteArray().size <= 32768)
            val root = Json.parseToJsonElement(text).jsonObject
            val item = requireNotNull(root["mcpServers"] ?: root["mcp_servers"]).jsonObject.entries.single()
            val config = item.value.jsonObject
            require(("command" in config) != ("url" in config))
            val target = requireNotNull(config["command"] ?: config["url"]).jsonPrimitive
            require(target.isString && ("args" !in config || "command" in config))
            return McpDraft(
                name = item.key,
                target = target.content,
                command = "command" in config,
                args = config["args"]?.jsonArray?.toString() ?: "[]",
                redacted = (config.keys - setOf("command", "url", "args")).isNotEmpty(),
            ).also { it.validated() }
        }
    }
}
