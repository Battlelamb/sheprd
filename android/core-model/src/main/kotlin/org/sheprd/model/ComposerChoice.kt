package org.sheprd.model

/** Both the + sheet and slash completion use the current chat's choices. */
data class ComposerChoice(
    val tab: Tab,
    val title: String,
    val detail: String,
    val insertion: String,
    val shortcut: TextShortcut? = null,
) {
    enum class Tab { Commands, Shortcuts, Skills }

    val opensSession get() = insertion.isEmpty()

    /** Codex accepts these two commands only as the whole prompt. */
    fun applyingTo(draft: String, agent: String, hasAttachments: Boolean = false): String? {
        val query = slashQuery(draft)
        if (tab == Tab.Commands && agent.equals("codex", ignoreCase = true) && (title == "/review" || title == "/compact")) {
            if (hasAttachments || !(draft.isBlank() || (query != null && matches(query, inline = true)))) return null
            return insertion
        }
        return when {
            query != null -> insertion
            shortcut != null -> shortcut.appendedTo(draft)
            else -> insertion + draft
        }
    }

    fun matches(query: String, inline: Boolean) =
        title.contains(query, ignoreCase = true) ||
            (tab == Tab.Skills && ':' in query && insertion.contains(query, ignoreCase = true)) ||
            (!inline && detail.contains(query, ignoreCase = true))

    companion object {
        fun slashQuery(draft: String): String? =
            if (draft.startsWith("/") && draft.indexOf('/', 1) < 0 && draft.none(Char::isWhitespace)) draft.drop(1) else null

        fun choices(commands: List<SlashCommand>, shortcuts: List<TextShortcut>, session: Boolean, model: Boolean) = buildList {
            val seen = mutableSetOf<String>()
            for (command in commands) {
                if (command.name.isEmpty() || !seen.add(command.name)) continue
                val skill = command.name.startsWith("skill:")
                val title = if (skill) command.name.removePrefix("skill:") else "/" + command.name
                val detail = listOfNotNull(command.hint, command.description).filter(String::isNotEmpty).joinToString(" · ")
                add(ComposerChoice(if (skill) Tab.Skills else Tab.Commands, title, detail, "/" + command.name + " "))
            }
            if (session && model && "model" !in seen) {
                add(ComposerChoice(Tab.Commands, "/model", "Change the model or reasoning effort", ""))
            }
            if (session && "status" !in seen) {
                add(ComposerChoice(Tab.Commands, "/status", "Check context and usage", ""))
            }
            shortcuts.forEach { add(ComposerChoice(Tab.Shortcuts, it.label, it.expansion, it.expansion, it)) }
        }

        /** Normalized agent key used to match cached chat commands across display names and ids. */
        fun agentCommandKey(agent: String?): String {
            val mark = AgentMark.named(agent)
            return if (mark == "generic") agent.orEmpty().trim().lowercase() else mark
        }

        /** Drops workspace-scoped skills (`skill:*`) when reusing commands outside the same project. */
        fun withoutSkills(commands: List<SlashCommand>): List<SlashCommand> =
            commands.filterNot { it.name.startsWith("skill:") }

        private fun normalizedPath(path: String?): String {
            val trimmed = path.orEmpty().trim()
            return if (trimmed.length > 1) trimmed.trimEnd('/').ifEmpty { "/" } else trimmed
        }

        /**
         * Splits [workspaces] into `(sameProject, otherProjects)` for [folder] and optional [repository].
         * When no project is known yet, all workspaces stay in `otherProjects` so project-only skills
         * are never offered blindly.
         */
        fun projectWorkspaces(
            workspaces: List<Home.Workspace>,
            folder: String?,
            repository: NewSources.Repository? = null,
        ): Pair<List<Home.Workspace>, List<Home.Workspace>> {
            val target = normalizedPath(folder)
            if (target.isEmpty() && repository == null) return emptyList<Home.Workspace>() to workspaces
            val direct = if (target.isEmpty()) emptyList() else workspaces.filter { normalizedPath(it.cwd) == target }
            val worktreeKeys = direct.mapNotNull { it.worktree?.key }.toSet()
            val repoKeys = buildSet {
                repository?.let { add("${it.host.lowercase()}/${it.owner.lowercase()}/${it.repo.lowercase()}") }
                direct.mapNotNull { it.github }.forEach {
                    add("${it.host.lowercase()}/${it.owner.lowercase()}/${it.name.lowercase()}")
                }
            }
            val same = workspaces.filter { ws ->
                (target.isNotEmpty() && normalizedPath(ws.cwd) == target) ||
                    (ws.worktree?.key != null && ws.worktree.key in worktreeKeys) ||
                    (ws.github != null && "${ws.github.host.lowercase()}/${ws.github.owner.lowercase()}/${ws.github.name.lowercase()}" in repoKeys)
            }
            val sameIds = same.mapTo(HashSet()) { it.id }
            return same to workspaces.filterNot { it.id in sameIds }
        }
    }
}
