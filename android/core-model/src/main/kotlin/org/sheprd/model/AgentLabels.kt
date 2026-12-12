package org.sheprd.model

import kotlinx.serialization.Serializable

/** Only changed sections go to the host, each with its original values for conflict detection. */
@Serializable
data class LabelEdit(
    val pane: String,
    val target: String?,
    val workspace: String,
    val cwd: String,
    val agent: Change?,
    val worktree: Change?,
) {
    @Serializable
    data class Change(val before: List<String>, val after: List<String>)
}

@Serializable
data class AgentLabels(
    val key: PaneKey,
    val title: String,
    val host: String,
    val workspace: String,
    val place: String,
    val cwd: String,
    val original: List<String>,
    val originalShared: List<String>,
    val agent: List<String> = original,
    val shared: List<String> = originalShared,
    val target: String? = null,
) {
    enum class Scope { AGENT, WORKTREE }

    val canShare: Boolean get() = folder(workspace, cwd) != null

    operator fun get(scope: Scope) = if (scope == Scope.AGENT) agent else shared

    fun replacing(scope: Scope, names: List<String>) =
        if (scope == Scope.AGENT) copy(agent = names) else copy(shared = names)

    val edit: LabelEdit?
        get() {
            if (agent == original && shared == originalShared) return null
            return LabelEdit(
                key.pane, target, workspace, cwd,
                if (agent != original) LabelEdit.Change(original, agent) else null,
                if (shared != originalShared) LabelEdit.Change(originalShared, shared) else null,
            )
        }

    fun suggestions(scope: Scope, library: List<String>, query: String): List<String> {
        val used = get(scope).mapTo(mutableSetOf()) { it.lowercase() }
        val text = clean(query) ?: query.trim()
        return (library + agent + shared).filter { used.add(it.lowercase()) && it.contains(text, ignoreCase = true) }
    }

    fun agentCount(home: Home): Int = home.workspaces.filter { it.sharesLabels() }.sumOf { w ->
        w.chats.size + w.terminals.count { it.agent != null }
    }

    // Checkout labels follow the folder within its WSL distribution, across sessions.
    private fun Home.Workspace.sharesLabels(): Boolean =
        canShare && folder(id, this.cwd) == this@AgentLabels.cwd && distribution(id) == distribution(workspace)

    /** Only the demo updates Home locally. Other devices receive the host's published snapshot. */
    fun applyTo(home: Home): Home = home.copy(
        workspaces = home.workspaces.map { w ->
            w.copy(
                labels = if (w.sharesLabels()) shared else w.labels,
                chats = w.chats.map { if (it.pane == key.pane) it.copy(labels = agent) else it },
                terminals = w.terminals.map { t ->
                    if (t.agent?.pane == key.pane) t.copy(agent = t.agent.copy(labels = agent)) else t
                },
            )
        },
    )

    companion object {
        const val LIMIT = 8
        const val LENGTH = 24

        private fun distribution(id: String) =
            if (id.startsWith("herdr:")) id.substringAfter(':').substringBefore(':').substringAfter('@', "") else ""

        private fun folder(id: String, cwd: String): String? {
            val local = if (id.startsWith("herdr:")) id.substringAfter(':').substringAfter(':') else id
            return cwd.takeIf {
                local != "core:terminals" && local != "tmux:chats" && it.isNotEmpty() &&
                    it.toByteArray().size <= 4096 && it.none(Char::isISOControl)
            }
        }

        fun clean(input: String): String? {
            if (input.any(Char::isISOControl)) return null
            val name = input.trim().split(Regex("[\\p{Z}]+")).joinToString(" ")
            return name.takeIf { it.codePointCount(0, it.length) in 1..LENGTH }
        }

        fun from(row: HomeRow): AgentLabels? {
            val key = when (row) {
                is HomeRow.Chat -> row.item.key
                is HomeRow.AgentTerminal -> row.item.agent?.pane?.let { PaneKey(row.computer.device, it) } ?: return null
            }
            val (title, labels, target) = when (row) {
                is HomeRow.Chat -> Triple(row.item.chat.title, row.item.chat.labels, row.item.chat.labelTarget)
                is HomeRow.AgentTerminal -> Triple(row.item.title, row.item.agent?.labels, row.item.agent?.labelTarget)
            }
            return AgentLabels(
                key, title, row.computer.name, row.workspace.id, row.workspace.label,
                row.workspace.cwd, labels.orEmpty(), row.workspace.labels.orEmpty(),
                target = target,
            )
        }

        fun library(home: Home): List<String> = buildList {
            for (w in home.workspaces) {
                addAll(w.labels.orEmpty())
                w.chats.forEach { addAll(it.labels.orEmpty()) }
                w.terminals.forEach { addAll(it.agent?.labels.orEmpty()) }
            }
        }.distinctBy { it.lowercase() }.sortedWith(String.CASE_INSENSITIVE_ORDER)
    }
}

/** The filter matches a whole displayed label, independently of text search and computer tags. */
fun Home.Workspace.matchesAgentLabel(filter: String?, agent: List<String>?): Boolean {
    if (filter == null) return true
    val key = filter.lowercase()
    return agent.orEmpty().any { it.lowercase() == key } || labels.orEmpty().any { it.lowercase() == key }
}
