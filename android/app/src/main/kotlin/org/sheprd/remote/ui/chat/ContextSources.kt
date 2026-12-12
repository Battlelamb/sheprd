package org.sheprd.remote.ui.chat

import kotlinx.coroutines.CancellationException
import org.sheprd.github.PullRequestDetail
import org.sheprd.model.*
import org.sheprd.model.DraftContext.Kind
import org.sheprd.remote.data.FleetController
import org.sheprd.remote.data.files
import org.sheprd.remote.ui.DetailRoute

internal sealed interface ContextChoice {
    data class File(val route: DetailRoute.Files) : ContextChoice
    data class Chat(val item: ChatItem) : ContextChoice
    data class Pull(val number: Long) : ContextChoice
    data class Terminal(val pane: String, val tab: String, val name: String) : ContextChoice
}

internal data class ContextResult(val label: String, val detail: String, val choice: ContextChoice)

internal class ContextScope(val fleet: FleetController, val owner: ChatItem, val epoch: String) {
    val key = WorkspaceKey(owner.key.device, owner.workspace.id)
    val origin = "${owner.computer.name} · ${owner.workspace.label}"
    fun context(kind: Kind, label: String) = DraftContext(key.device, key.workspace, epoch, kind, label, origin)

    suspend fun source(workspace: String, pane: String, tab: String? = null): ContextAnswer {
        val (client, bearer) = fleet.sessionFor(key.device)
        return client.draftSource(workspace, pane, tab, bearer)
    }

    suspend fun files(): DetailRoute.Files {
        val branch = owner.workspace.branch?.takeIf { it.isNotBlank() } ?: error("No supported branch")
        return DetailRoute.Files(key, branch, fleet.files(key, FileQuery("probe", branch)).checkout)
    }

    private fun repository(): Home.GitHubRepository {
        val repo = owner.workspace.github ?: error("No GitHub repository for this workspace")
        val host = fleet.settings.value.githubHost.ifBlank { "github.com" }
        require(repo.host.equals(host, true) && repo.host.matches(Regex("[A-Za-z0-9.-]+")) &&
            repo.fullName.matches(Regex("[A-Za-z0-9_.-]+/[A-Za-z0-9_.-]+"))) { "Check the configured GitHub host." }
        return repo
    }

    fun ownsPull(item: DraftContext): Boolean {
        val repo = owner.workspace.github ?: return false
        return item.workspace == key.workspace &&
            item.url.equals("https://${repo.host}/${repo.fullName}/pull/${item.number}", true)
    }

    suspend fun pull(number: Long): PullRequestDetail {
        val repo = repository()
        require(number in 1..Int.MAX_VALUE.toLong())
        val pr = fleet.loadPullRequestDetail(repo.host, repo.owner, repo.name, number).getOrThrow()
        require(pr.summary.number == number && pr.summary.url.equals("https://${repo.host}/${repo.fullName}/pull/$number", true)
            && pr.headOid?.matches(Regex("[a-fA-F0-9]{40}([a-fA-F0-9]{24})?")) == true) { "PR unavailable." }
        return pr
    }

    suspend fun results(kind: Kind?, query: String): List<ContextResult> {
        val ws = owner.workspace
        if (kind == Kind.TERMINAL) return ws.terminals.flatMap { terminal ->
            terminal.panes.map { pane ->
                val label = pane.label ?: terminal.label
                ContextResult(label, "${terminal.label} · ${pane.pane}", ContextChoice.Terminal(pane.pane, terminal.tab, label))
            }
        }
        if (kind == Kind.PR) {
            val repo = repository()
            val linked = ws.pullRequest?.number
            val pulls = fleet.contextPulls(repo)
            val exact = query.toLongOrNull()?.takeIf { it in 1..Int.MAX_VALUE.toLong() }
            if (pulls.isFailure && exact == null) error("Cannot load PRs. Check GitHub sign-in.")
            val candidates = pulls.getOrNull().orEmpty().filter {
                it.number.toString().contains(query) || it.title.contains(query, true) || it.branch.contains(query, true)
            }.map { it.number to it.title }.toMutableList()
            for (n in listOfNotNull(exact, linked)) {
                if (n.toString().startsWith(query) && candidates.none { it.first == n }) candidates.add(0, n to "Look up PR")
            }
            return candidates.sortedByDescending { it.first == linked }.map { (n, title) ->
                ContextResult("#$n $title", repo.fullName + if (n == linked) " · linked" else "", ContextChoice.Pull(n))
            }
        }
        val chats = fleet.state.value.chatItems.filter {
            it.key.device == key.device && it.key != owner.key && it.chat.title.contains(query, true)
        }.map { ContextResult(it.chat.title, "Chat · ${it.workspace.label} · ${it.key.pane}", ContextChoice.Chat(it)) }
        if (kind == Kind.CHAT) return chats
        return try {
            val route = files()
            val result = fleet.files(key, FileQuery(if (query.isEmpty()) "list" else "name", route.branch, route.checkout, query = query))
            val paths = result.entries.filterNot { it.directory }.take(8).map {
                ContextResult(it.path, "File · ${route.branch}", ContextChoice.File(route.copy(path = it.path)))
            }
            paths.take(2) + chats.take(2) + paths.drop(2) + chats.drop(2) +
                ContextResult("Browse Files", if (result.partial || result.more) "More results" else origin, ContextChoice.File(route))
        } catch (e: Exception) {
            if (e is CancellationException || chats.isEmpty()) throw e
            chats
        }
    }

    suspend fun currentFile(item: DraftContext): WorktreeDocument {
        require(item.workspace == key.workspace) { "Workspace changed" }
        val req = FileQuery("read", requireNotNull(item.branch), requireNotNull(item.checkout), requireNotNull(item.path))
        val current = fleet.files(key, req).document
        require(current != null && current.path == item.path) { "File unavailable." }
        return current
    }

    suspend fun checkDestination() {
        require(epoch.isNotBlank() && source(key.workspace, owner.key.pane).epoch == epoch) {
            "Chat changed. Reopen the chat."
        }
    }

    suspend fun check(item: DraftContext) {
        when (item.kind) {
            Kind.FILE -> {
                require(currentFile(item).revision == item.revision) {
                    "${item.label} changed. Reopen in Files and select again."
                }
            }
            Kind.CHAT -> require(item.epoch != null && source(item.workspace, requireNotNull(item.pane)).epoch == item.epoch) {
                "Chat changed. Select it again or remove the reference."
            }
            Kind.PR -> {
                require(ownsPull(item)) {
                    "PR repository changed. Choose the PR again."
                }
                require(pull(requireNotNull(item.number)).headOid == item.revision) { "PR head changed. Review and refresh the reference." }
            }
            Kind.TERMINAL -> Unit // Captured data stays usable after the terminal closes.
        }
    }

    suspend fun verify(items: List<DraftContext>, progress: (String) -> Unit) {
        DraftContext.validate(items, key.device, epoch)
        for (item in items) {
            progress("Checking ${item.title}")
            check(item)
        }
        progress("Checking destination")
        checkDestination()
        require(ChatDrafts[owner.key].context == items) { "Draft changed. Review before sending." }
        progress("Sending message")
    }
}

internal suspend fun sendWithContext(
    app: android.content.Context, picker: DraftPicker, scope: ContextScope?,
    words: String, uris: List<android.net.Uri>, items: List<DraftContext>,
): String? {
    if (scope == null) return "Reconnect to this chat before sending."
    suspend fun checkQueue() {
        require(scope.fleet.outbox.canSendContext(picker.key, scope.owner.computer.fingerprint.hex)) {
            "Check the outbox and send earlier messages before sending context."
        }
    }
    picker.progress = "Preparing message"
    return try {
        checkQueue()
        val message = DraftContext.message(words, items)
        require(message.toByteArray().size <= 256 * 1024) { "Message exceeds 256 KiB." }
        val images = kotlinx.coroutines.withContext(kotlinx.coroutines.Dispatchers.IO) {
            uris.map { uri ->
                app.contentResolver.openInputStream(uri)?.use { input ->
                    val output = java.io.ByteArrayOutputStream()
                    val buffer = ByteArray(8192)
                    while (true) {
                        val count = input.read(buffer)
                        if (count < 0) break
                        require(output.size() + count <= 3_500_000) { "Picture exceeds 3.5 MB." }
                        output.write(buffer, 0, count)
                    }
                    output.toByteArray()
                } ?: error("Picture unavailable")
            }
        }
        if (images.isNotEmpty()) picker.progress = "Uploading pictures"
        scope.fleet.uploadAndPrompt(picker.key, message, images, scope.epoch) {
            scope.verify(items) { picker.progress = it }
            checkQueue()
            val draft = ChatDrafts[picker.key]
            require(draft.text == words && draft.images == uris) { "Draft changed. Review before sending." }
        }
    } catch (e: CancellationException) { throw e }
    catch (e: Exception) { e.message ?: "Check context and try again." }
    finally { picker.progress = null }
}
