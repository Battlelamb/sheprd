package org.sheprd.remote.ui.chat

import androidx.activity.compose.BackHandler
import androidx.compose.foundation.Image
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.text.TextRange
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.input.TextFieldValue
import androidx.compose.ui.unit.dp
import androidx.compose.ui.window.Dialog
import androidx.compose.ui.window.DialogProperties
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.delay
import org.sheprd.github.GitHubPullSummary
import org.sheprd.model.*
import org.sheprd.model.DraftContext.Kind
import org.sheprd.remote.ui.DetailRoute
import org.sheprd.remote.ui.design.Tokens
import org.sheprd.remote.ui.workspaces.FilesScreen
import org.sheprd.remote.ui.workspaces.SourceSelection

internal data class ContextPage(
    val kind: Kind? = null,
    val choice: ContextChoice? = null,
    val inspect: DraftContext? = null,
    val trigger: ContextTrigger? = null,
)

internal class DraftPicker(val key: PaneKey) {
    var field by mutableStateOf(TextFieldValue())
    var page by mutableStateOf<ContextPage?>(null)
    var dismissed by mutableStateOf<ContextTrigger?>(null)
    var progress by mutableStateOf<String?>(null)

    fun commit(scope: ContextScope, selected: ContextPage, item: DraftContext) {
        val draft = ChatDrafts[key]
        val prior = selected.inspect
        val items = if (prior == null) draft.context + item else {
            require(prior in draft.context) { "Item removed." }
            draft.context.map { if (it == prior) item else it }
        }
        DraftContext.validate(items, key.device, scope.epoch)
        val trigger = selected.trigger
        val words = if (trigger != null) {
            val updated = trigger.removing(draft.text) ?: error("Draft changed. Close and select again.")
            field = TextFieldValue(updated, TextRange(trigger.start))
            updated
        } else draft.text
        ChatDrafts.update(key) { it.copy(text = words, context = items) }
        page = null
    }
}

@Composable
internal fun ContextTray(items: List<DraftContext>, inspect: (DraftContext?) -> Unit) {
    Row(verticalAlignment = Alignment.CenterVertically) {
        Text("Local context · ${items.size}", style = MaterialTheme.typography.labelMedium, modifier = Modifier.weight(1f))
        TextButton({ inspect(null) }) { Text("Preview message") }
    }
    val visible = items.take(if (items.size > 4) 3 else 4)
    for (pair in visible.chunked(2)) {
        Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(Tokens.Space.s)) {
            pair.forEach { item ->
                Box(Modifier.weight(1f)) {
                    AssistChip(onClick = { inspect(item) }, label = { Text(item.title, maxLines = 1) })
                }
            }
            if (items.size > 4 && pair.size == 1) {
                var more by remember { mutableStateOf(false) }
                Box(Modifier.weight(1f)) {
                    TextButton({ more = true }) { Text("+${items.size - 3} more") }
                    DropdownMenu(expanded = more, onDismissRequest = { more = false }) {
                        items.drop(3).forEach { item ->
                            DropdownMenuItem(text = { Text(item.title) }, onClick = { more = false; inspect(item) })
                        }
                    }
                }
            }
        }
    }
}

@Composable
internal fun ContextPanel(
    scope: ContextScope, picker: DraftPicker, sending: Boolean,
    open: (AgentRoute) -> Unit, openPull: (GitHubPullSummary) -> Unit,
) {
    val draft = ChatDrafts[picker.key]
    val field = picker.field
    val match = remember(field, draft.text) {
        if (field.composition == null && field.selection.collapsed && field.text == draft.text)
            ContextTrigger.detect(field.text, field.selection.start) else null
    }
    LaunchedEffect(draft.text) { picker.dismissed = null }
    val page = picker.page
    if (sending) {
        picker.progress?.let { Text(it, style = MaterialTheme.typography.labelMedium) }
        return
    }
    if (match != null && page == null && match != picker.dismissed) {
        Row {
            Box(Modifier.weight(1f).heightIn(max = 168.dp)) {
                ContextResults(scope, if (match.pull) Kind.PR else null, match.query) {
                    picker.page = ContextPage(choice = it, trigger = match)
                }
            }
            TextButton({ picker.dismissed = match }) { Text("Hide") }
        }
    } else if (draft.context.isNotEmpty()) {
        ContextTray(draft.context) { picker.page = ContextPage(inspect = it) }
    }
    if (page != null) ContextDialog(scope, picker, page, draft, open, openPull)
}

@Composable
private fun ContextResults(scope: ContextScope, kind: Kind?, query: String, choose: (ContextChoice) -> Unit) {
    var retry by remember { mutableIntStateOf(0) }
    var result by remember(kind, query, scope.key, scope.epoch, retry) { mutableStateOf<Result<List<ContextResult>>?>(null) }
    LaunchedEffect(kind, query, scope.key, scope.epoch, retry) {
        delay(220)
        result = runCatching { scope.results(kind, query) }
    }
    val rows = result?.getOrNull()
    when {
        result == null -> Text("Searching ${scope.origin}…")
        rows == null -> TextButton({ retry++ }) { Text((result?.exceptionOrNull()?.message ?: "Unavailable") + " · Retry") }
        rows.isEmpty() -> Text("No matches on ${scope.origin}")
        else -> LazyColumn {
            items(rows) { row ->
                Column(Modifier.fillMaxWidth().heightIn(min = Tokens.Size.tapTargetAndroid)
                    .clickable { choose(row.choice) }.padding(Tokens.Space.s)) {
                    Text(row.label, maxLines = 1)
                    Text(row.detail, style = MaterialTheme.typography.labelMedium)
                }
            }
        }
    }
}

@Composable
private fun ContextDialog(
    scope: ContextScope, picker: DraftPicker, page: ContextPage, draft: ChatDraft,
    open: (AgentRoute) -> Unit, openPull: (GitHubPullSummary) -> Unit,
) {
    val original = remember { scope.key to scope.epoch }
    if (original != (scope.key to scope.epoch)) {
        LaunchedEffect(Unit) { picker.page = null }
        return
    }
    var choice by remember(page) { mutableStateOf(page.choice) }
    var route by remember { mutableStateOf<DetailRoute.Files?>(null) }
    var candidate by remember { mutableStateOf<DraftContext?>(null) }
    var rows by remember { mutableStateOf(emptyList<String>()) }
    var busy by remember { mutableStateOf(false) }
    var issue by remember { mutableStateOf<String?>(null) }
    var retry by remember { mutableIntStateOf(0) }
    var query by remember { mutableStateOf("") }
    var confirmed by remember { mutableStateOf(false) }
    var comparison by remember { mutableStateOf<String?>(null) }
    var destinationReady by remember { mutableStateOf(page.kind == null && page.choice == null) }
    val inspected = page.inspect
    val close = { picker.page = null }
    fun commit(item: DraftContext) {
        try { picker.commit(scope, page, item) }
        catch (e: Exception) { issue = e.message }
    }
    LaunchedEffect(choice, retry) {
        busy = true
        confirmed = false
        issue = null
        try {
            if (!destinationReady) {
                try { scope.checkDestination() }
                catch (e: CancellationException) { throw e }
                catch (_: Exception) { error("Cannot verify chat. Reconnect or update Sheprd on the computer.") }
                destinationReady = true
            }
            when (val result = choice) {
                is ContextChoice.File -> route = result.route
                is ContextChoice.Chat -> {
                    val chat = result.item
                    val epoch = scope.source(chat.workspace.id, chat.key.pane).epoch ?: error("Chat unavailable")
                    candidate = scope.context(Kind.CHAT, chat.chat.title).copy(
                        workspace = chat.workspace.id, pane = chat.key.pane, epoch = epoch,
                        origin = "${chat.computer.name} · ${chat.workspace.label}",
                    )
                }
                is ContextChoice.Pull -> {
                    val detail = scope.pull(result.number)
                    candidate = scope.context(Kind.PR, "#${result.number} ${detail.summary.title}").copy(
                        number = result.number, url = detail.summary.url, revision = detail.headOid,
                    )
                }
                is ContextChoice.Terminal -> {
                    rows = scope.source(scope.key.workspace, result.pane, result.tab).rows.orEmpty()
                    require(rows.isNotEmpty()) { "No visible output." }
                    candidate = scope.context(Kind.TERMINAL, result.name).copy(
                        pane = result.pane, tab = result.tab, capturedAt = System.currentTimeMillis(),
                    )
                }
                null -> when {
                    page.kind == Kind.FILE -> route = scope.files()
                    inspected != null -> {
                        comparison = null
                        if (inspected.kind == Kind.FILE) {
                            val current = scope.currentFile(inspected)
                            if (current.revision != inspected.revision) {
                                val first = inspected.first
                                val last = inspected.last
                                if (first != null && last != null) comparison = kotlinx.coroutines.withContext(kotlinx.coroutines.Dispatchers.Default) {
                                    WorktreeDocument.excerpt(current.text.split('\n'), first..last)
                                }
                                error("File changed. Reopen in Files and select again.")
                            }
                        } else scope.check(inspected)
                        confirmed = true
                    }
                }
            }
        } catch (e: CancellationException) { throw e }
        catch (e: Exception) { issue = e.message ?: "Source unavailable. Reconnect or update the computer." }
        finally { busy = false }
    }
    Dialog(onDismissRequest = close, properties = DialogProperties(usePlatformDefaultWidth = false)) {
        Surface(Modifier.fillMaxSize()) {
            Column(Modifier.safeDrawingPadding().imePadding().padding(horizontal = Tokens.Space.xl)) {
                Row(verticalAlignment = Alignment.CenterVertically) {
                    Text(page.kind?.title ?: inspected?.title ?: if (page.choice != null) "Add context" else "Preview message",
                        Modifier.weight(1f), style = MaterialTheme.typography.titleMedium, maxLines = 1)
                    TextButton(close) { Text("Close") }
                }
                Text(scope.origin + " → " + scope.owner.chat.title, style = MaterialTheme.typography.labelMedium)
                issue?.let { message ->
                    Text(message, color = MaterialTheme.colorScheme.error, maxLines = 4)
                    TextButton({ retry++ }) { Text("Retry") }
                }
                val file = route
                val item = candidate
                if (busy) Text("Checking source…")
                when {
                    busy && inspected == null -> Unit
                    !destinationReady -> Unit
                    file != null -> {
                        val back = {
                            if (file.path != null && page.kind == Kind.FILE) route = file.copy(path = null, line = null)
                            else close()
                        }
                        BackHandler(onBack = back)
                        key(file) {
                            FilesScreen(scope.fleet, file, back, attach = { doc, range, excerpt ->
                                commit(scope.context(Kind.FILE, doc.path.substringAfterLast('/')).copy(
                                    path = doc.path, branch = file.branch, checkout = file.checkout,
                                    revision = doc.revision, first = range?.first, last = range?.last, text = excerpt,
                                ))
                            }) { route = it }
                        }
                    }
                    item != null && item.kind == Kind.TERMINAL -> TerminalQuote(rows) { range, excerpt ->
                        commit(item.copy(first = range.first, last = range.last, text = excerpt))
                    }
                    item != null -> {
                        Text(item.label)
                        Text(item.rendered())
                        Text("Reference only. No transcript or diff will be included.")
                        Button({ commit(item) }) { Text(if (inspected == null) "Add to draft" else "Replace in draft") }
                    }
                    inspected != null -> Column(Modifier.verticalScroll(rememberScrollState())) {
                        Text(inspected.rendered(), fontFamily = FontFamily.Monospace)
                        comparison?.let {
                            Text("Current lines on the computer", style = MaterialTheme.typography.titleSmall)
                            Text(it, fontFamily = FontFamily.Monospace)
                        }
                        val pane = inspected.pane
                        val tab = inspected.tab
                        when (inspected.kind) {
                            Kind.FILE -> if (scope.key.workspace == inspected.workspace) {
                                TextButton({
                                    choice = ContextChoice.File(DetailRoute.Files(scope.key, inspected.branch.orEmpty(),
                                        inspected.checkout.orEmpty(), inspected.path, inspected.first.takeIf { confirmed }))
                                }) { Text("Reopen in Files") }
                            }
                            Kind.CHAT -> if (confirmed && pane != null) {
                                TextButton({ close(); open(AgentRoute.Chat(PaneKey(inspected.device, pane), inspected.label)) }) { Text("Open chat") }
                            }
                            Kind.PR -> if (scope.ownsPull(inspected)) inspected.number?.let { n ->
                                TextButton({ choice = ContextChoice.Pull(n) }) { Text("Review latest head") }
                                if (confirmed) scope.owner.workspace.github?.let { repo ->
                                    TextButton({
                                        close()
                                        openPull(GitHubPullSummary(repo.host, repo.owner, repo.name, n, inspected.label, inspected.url.orEmpty()))
                                    }) { Text("Open pull request") }
                                }
                            }
                            Kind.TERMINAL -> if (tab != null && pane != null && scope.key.workspace == inspected.workspace &&
                                scope.owner.workspace.terminals.any { t -> t.tab == tab && t.panes.any { it.pane == pane } }) {
                                TextButton({ choice = ContextChoice.Terminal(pane, tab, inspected.label) }) { Text("Reopen visible output") }
                            } else Text("Terminal closed. You can keep these captured lines.")
                        }
                        TextButton({
                            ChatDrafts.update(picker.key) { it.copy(context = it.context - inspected) }
                            close()
                        }) { Text("Remove from draft", color = MaterialTheme.colorScheme.error) }
                    }
                    page.kind != null && page.kind != Kind.FILE -> {
                        if (page.kind != Kind.TERMINAL) OutlinedTextField(query, { query = it }, label = { Text("Search") })
                        ContextResults(scope, page.kind, query) { choice = it }
                    }
                    page.kind == null && page.choice == null -> Column(Modifier.verticalScroll(rememberScrollState())) {
                        Text("To ${scope.owner.chat.title}", style = MaterialTheme.typography.titleMedium)
                        Text(DraftContext.message(draft.text, draft.context))
                        draft.images.forEach { uri -> rememberThumbnail(uri)?.let { Image(it, "Attached picture") } }
                        Text("References exclude chat history and PR diffs.", style = MaterialTheme.typography.labelMedium)
                    }
                }
            }
        }
    }
}

@Composable
private fun ColumnScope.TerminalQuote(rows: List<String>, add: (IntRange, String) -> Unit) {
    var selection by remember { mutableStateOf<IntRange?>(null) }
    var anchor by remember { mutableStateOf<Int?>(null) }
    Text("Frozen output · Tap the first and last row. Check for secrets.")
    LazyColumn(Modifier.weight(1f)) {
        items(rows.size) { index ->
            val n = index + 1
            val selected = selection?.contains(n) == true
            Surface(onClick = {
                selection = anchor?.let { minOf(it, n)..maxOf(it, n) } ?: (n..n)
                anchor = if (anchor == null) n else null
            }, selected = selected, modifier = Modifier.fillMaxWidth().heightIn(min = Tokens.Size.tapTargetAndroid),
                color = if (selected) MaterialTheme.colorScheme.primaryContainer else MaterialTheme.colorScheme.surface) {
                Text((if (selected) "✓ " else "  ") + "$n  " + rows[index], fontFamily = FontFamily.Monospace)
            }
        }
    }
    val excerpt = selection?.let { WorktreeDocument.excerpt(rows, it) }
    if (selection != null && excerpt == null) Text("Select up to 100 rows and 8 KiB.")
    SourceSelection(rows.size, selection) { selection = it; anchor = null }
    Button({ selection?.let { if (excerpt != null) add(it, excerpt) } }, enabled = !excerpt.isNullOrBlank()) {
        Text("Add to draft")
    }
}
