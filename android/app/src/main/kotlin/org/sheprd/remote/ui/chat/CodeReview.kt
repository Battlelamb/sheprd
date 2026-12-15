package org.sheprd.remote.ui.chat

import androidx.compose.foundation.background
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.itemsIndexed
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.rounded.ArrowBack
import androidx.compose.material.icons.rounded.*
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.sp
import androidx.compose.ui.window.Dialog
import androidx.compose.ui.window.DialogProperties
import androidx.lifecycle.ViewModel
import androidx.lifecycle.viewModelScope
import androidx.lifecycle.viewmodel.compose.viewModel
import java.text.DateFormat
import java.util.Date
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.isActive
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import org.sheprd.model.*
import org.sheprd.remote.data.ChatViewState
import org.sheprd.remote.data.FleetController
import org.sheprd.remote.ui.design.AgentIcon
import org.sheprd.remote.ui.design.SheprdButton
import org.sheprd.remote.ui.design.Tokens
import org.sheprd.remote.ui.design.current
import org.sheprd.remote.ui.theme.LocalCodeFontFamily
import org.sheprd.remote.ui.workspaces.ChangesScreen

/** One conversation's private review. Only the explicit send action talks to the chat. */
internal class ReviewSession(val pane: PaneKey, val epoch: String?) : ViewModel() {
    var hideTests by mutableStateOf(false)
    var showing by mutableStateOf(false)
    var turns by mutableStateOf(emptyList<ReviewTurn>())
    var selected by mutableLongStateOf(0L)
    var scope by mutableStateOf<ChangeScope?>(null)
    var loading by mutableStateOf(false)
    var path by mutableStateOf<String?>(null)
    var file by mutableStateOf<FileDiff?>(null)
    var fileError by mutableStateOf<String?>(null)
    var preview by mutableStateOf(false)
    // Never put JPEGs in a saved-state Bundle or the ordinary composer.
    var adjustedImages by mutableStateOf(emptyList<ByteArray>())
    var editingImages by mutableStateOf<List<ByteArray>?>(null)
    var comments by mutableStateOf(emptyList<ReviewComment>())
    var delivery by mutableStateOf("Sending review…")
    var sending by mutableStateOf(false)
    var error by mutableStateOf<String?>(null)
    private var reading: Job? = null
    private var history: Job? = null
    val current get() = turns.firstOrNull { it.id == selected }
    fun label(id: Long): String {
        val index = turns.indexOfFirst { it.id == id }
        return if (index < 0) "Turn unavailable" else "Turn ${turns.size - index}"
    }
    val turnTitle get() = if (selected == turns.firstOrNull()?.id) "Latest turn" else label(selected)
    val source get() = scope?.label ?: (label(selected) + if (current?.reportedEdits == true) " · Reported edits only" else "")
    fun count(path: String) = comments.count { it.path == path && it.source == source }

    fun open(id: Long, entries: List<Entry>) {
        selected = id
        scope = null
        showing = true
        loading = true
        history?.cancel()
        history = viewModelScope.launch {
            turns = withContext(Dispatchers.Default) { ReviewTurn.history(entries) }
            loading = false
        }
    }

    fun openFile(name: String, fleet: FleetController, workspace: WorkspaceKey) {
        reading?.cancel()
        path = name
        fileError = null
        file = null
        val git = scope
        if (git == null) {
            file = current?.files?.firstOrNull { it.path == name }
            if (file == null) fileError = "Turn unavailable"
            return
        }
        reading = viewModelScope.launch {
            val result = fleet.loadFileDiff(workspace.device, workspace.workspace, name, git)
            if (path != name || !isActive) return@launch
            result.onSuccess { file = it }.onFailure { fileError = it.message ?: "Could not load changes" }
        }
    }

    fun closeReview() {
        history?.cancel()
        reading?.cancel()
        adjustedImages = emptyList()
        editingImages = null
        preview = false
        path = null
        file = null
        turns = emptyList()
        showing = false
    }

    fun back() {
        if (sending) return
        when {
            preview -> preview = false
            path != null -> { adjustedImages = emptyList(); reading?.cancel(); file = null; path = null }
            else -> closeReview()
        }
    }

    fun save(comment: ReviewComment, index: Int? = null): Boolean {
        val next = comments.toMutableList()
        if (index != null) next[index] = comment else next.add(comment)
        if (ReviewComment.prompt(next) == null) return false
        comments = next
        error = null
        return true
    }

    fun canWrite(chat: ChatViewState) =
        chat.key == pane && chat.cursor?.epoch == epoch && chat.transcript?.readOnly == false

    fun send(
        chat: ChatViewState,
        current: () -> ChatViewState = { chat },
        upload: suspend (ByteArray) -> String = { error("Image upload unavailable") },
        outboxClear: suspend () -> Boolean,
        checkDestination: suspend () -> Unit,
        submit: suspend (PaneKey, ChatCommand, String) -> String?,
    ) {
        if (sending) return
        val text = ReviewComment.prompt(comments) ?: return
        if (epoch.isNullOrBlank() || !canWrite(current()) || !current().connected) {
            error = "The chat changed. Reopen the review."
            return
        }
        val images = comments.flatMap { it.images }
        sending = true
        delivery = "Sending review…"
        error = null
        viewModelScope.launch {
            try {
                suspend fun ready(): Boolean {
                    if (!outboxClear()) {
                        error = "Check the outbox and send earlier messages before sending this review."
                        return false
                    }
                    val latest = current()
                    if (canWrite(latest) && latest.connected) return true
                    error = "Reconnect to the original chat before sending this review."
                    return false
                }
                if (!ready()) return@launch
                val ids = mutableListOf<String>()
                for ((index, bytes) in images.withIndex()) {
                    if (index > 0 && !ready()) return@launch
                    delivery = "Uploading image ${index + 1} of ${images.size}…"
                    try {
                        ids.add(upload(bytes))
                    } catch (e: kotlinx.coroutines.CancellationException) {
                        throw e
                    } catch (e: Exception) {
                        error = "Image ${index + 1} failed to upload. ${e.message.orEmpty()}"
                        return@launch
                    }
                }
                delivery = "Checking destination…"
                checkDestination()
                if (!ready()) return@launch
                delivery = "Sending review…"
                error = submit(pane, ChatCommand.Prompt(text, ids), epoch)
                if (error == null) {
                    comments = emptyList()
                    closeReview()
                }
            } catch (e: kotlinx.coroutines.CancellationException) {
                throw e
            } catch (e: Exception) {
                error = e.message ?: "Check the destination and try again."
            } finally {
                sending = false
            }
        }
    }
}

@Composable
internal fun rememberReview(
    fleet: FleetController, chat: ChatViewState, workspace: Home.Workspace?, title: String,
    contextScope: ContextScope?, onOpenPull: (org.sheprd.github.GitHubPullSummary) -> Unit, current: () -> ChatViewState,
): ReviewSession? {
    val transcript = chat.transcript ?: return null
    if (workspace == null || transcript.readOnly) return null
    val pane = chat.key
    val session = viewModel<ReviewSession>(key = "review:${pane.device}:${pane.pane}:${chat.cursor?.epoch}") {
        ReviewSession(pane, chat.cursor?.epoch)
    }
    if (session.showing) {
        val key = WorkspaceKey(pane.device, workspace.id)
        Dialog(onDismissRequest = session::back, properties = DialogProperties(usePlatformDefaultWidth = false, dismissOnClickOutside = false)) {
            Surface(Modifier.fillMaxSize()) {
                Column(Modifier.imePadding()) {
                    Box(Modifier.weight(1f)) {
                        ChangesScreen(
                            fleet, key, session::back, onOpenPull,
                            onOpenFile = { path, _ -> session.openFile(path, fleet, key) }, review = session,
                        )
                    }
                    if (session.comments.isNotEmpty()) {
                        val count = session.comments.size
                        SheprdButton("Review $count ${if (count == 1) "comment" else "comments"}", { session.preview = true },
                            Modifier.fillMaxWidth().padding(Tokens.Space.xl), icon = Icons.Rounded.ChatBubbleOutline)
                    }
                }
                if (session.path != null) Surface(Modifier.fillMaxSize()) { ReviewDiff(session) { session.canWrite(current()) } }
                if (session.preview) Surface(Modifier.fillMaxSize()) {
                    ReviewPreview(session, title, transcript.agent, workspace.label) {
                        val owner = contextScope?.owner
                        if (contextScope == null || owner == null || owner.key != pane ||
                            contextScope.epoch != session.epoch || contextScope.key != key) {
                            session.error = "Reconnect to the original workspace and chat."
                            return@ReviewPreview
                        }
                        val pin = owner.computer.fingerprint.hex
                        session.send(chat, current, upload = { bytes ->
                            if (DemoData.owns(pane.device)) error("Demo mode")
                            val (client, bearer) = fleet.sessionFor(pane.device)
                            client.uploadChatImage(bytes, pane.pane, bearer)
                        }, outboxClear = {
                            fleet.outbox.canSendContext(pane, pin) && fleet.state.value.machines.any {
                                it.computer.device == pane.device && it.computer.fingerprint.hex == pin
                            }
                        }, checkDestination = contextScope::checkDestination, submit = fleet::sendChatCommand)
                    }
                }
            }
        }
    }
    return session
}

@Composable
internal fun TurnReviewCard(
    row: ChatListItem.TurnFooter,
    entries: List<Entry>,
    open: () -> Unit,
    wrapCompletion: @Composable (@Composable () -> Unit) -> Unit = { it() },
) {
    val id = row.turnId
    val changes by produceState<ChangeList?>(null, id) {
        value = withContext(Dispatchers.Default) { ReviewTurn.history(entries, only = id).firstOrNull()?.changes }
    }
    val list = changes
    val hasFiles = list != null && list.total > 0
    Column(Modifier.fillMaxWidth(), verticalArrangement = Arrangement.spacedBy(Tokens.Space.s)) {
        if (hasFiles) {
            ReviewChangesCard(list.total, list.files.sumOf { it.added ?: 0 }, list.files.sumOf { it.removed ?: 0 }, open)
        }
        wrapCompletion {
            TurnCompletion(row.summary, row.steps, review = if (hasFiles) null else open)
        }
    }
}

@Composable
internal fun ReviewChangesCard(files: Int, added: Int, removed: Int, open: () -> Unit) {
    Card(onClick = open, modifier = Modifier.fillMaxWidth(), shape = RoundedCornerShape(Tokens.Radius.md)) {
        Row(Modifier.padding(Tokens.Space.xl), verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(Tokens.Space.l)) {
            Icon(Icons.Rounded.Difference, null, tint = MaterialTheme.colorScheme.primary)
            Column(Modifier.weight(1f)) {
                Text("Review changes", style = MaterialTheme.typography.titleMedium)
                if (files > 0) Row(horizontalArrangement = Arrangement.spacedBy(Tokens.Space.m)) {
                    Text("$files ${if (files == 1) "file" else "files"}")
                    Text("+$added", color = Tokens.ToneInk.ready.current)
                    Text("−$removed", color = Tokens.ToneInk.attention.current)
                }
            }
            Icon(Icons.Rounded.ChevronRight, null)
        }
    }
}

@Composable
internal fun ReviewTurnPicker(session: ReviewSession) {
    var expanded by remember { mutableStateOf(false) }
    val turn = session.current
    Column {
        Card(onClick = { expanded = true }) {
            Row(Modifier.fillMaxWidth().padding(Tokens.Space.xl), verticalAlignment = Alignment.CenterVertically) {
                Column(Modifier.weight(1f)) {
                    Text(turn?.title ?: "Choose a response", maxLines = 2, overflow = TextOverflow.Ellipsis)
                    val date = turn?.ended?.let { " · " + DateFormat.getDateTimeInstance(DateFormat.SHORT, DateFormat.SHORT).format(Date(it)) }.orEmpty()
                    Text(session.label(session.selected) + date, style = MaterialTheme.typography.bodySmall)
                }
                Icon(Icons.Rounded.ExpandMore, "Choose turn")
            }
        }
        DropdownMenu(expanded, { expanded = false }) {
            session.turns.forEach { item ->
                DropdownMenuItem(text = { Text("${session.label(item.id)} · ${item.title}", maxLines = 2, overflow = TextOverflow.Ellipsis) },
                    onClick = { session.selected = item.id; expanded = false })
            }
        }
        if (turn != null && turn.files.isNotEmpty()) {
            Text(turn.attribution,
                Modifier.padding(top = Tokens.Space.m), style = MaterialTheme.typography.bodySmall)
        }
    }
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
internal fun ReviewPreview(session: ReviewSession, title: String, agent: String, workspace: String, send: () -> Unit) {
    var editing by androidx.compose.runtime.saveable.rememberSaveable { mutableStateOf<Int?>(null) }
    val comments = session.comments
    Column {
        TopAppBar(title = { Text("Review comments") }, navigationIcon = {
            IconButton(onClick = session::back, enabled = !session.sending) { Icon(Icons.AutoMirrored.Rounded.ArrowBack, "Back") }
        })
        LazyColumn(Modifier.weight(1f), contentPadding = PaddingValues(Tokens.Space.xl), verticalArrangement = Arrangement.spacedBy(Tokens.Space.l)) {
            item {
                Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(Tokens.Space.m)) {
                    AgentIcon(agent)
                    Column(Modifier.weight(1f)) {
                        Text(title, style = MaterialTheme.typography.titleMedium)
                        Text("$agent · $workspace", style = MaterialTheme.typography.bodySmall)
                    }
                    Icon(Icons.Rounded.Lock, null, tint = Tokens.StatusInk.done.current)
                    Text("Chat only", color = Tokens.StatusInk.done.current)
                }
            }
            item {
                val files = comments.map { it.path }.distinct().size
                Text("${comments.size} ${if (comments.size == 1) "comment" else "comments"} · $files ${if (files == 1) "file" else "files"}",
                    color = MaterialTheme.colorScheme.primary)
            }
            itemsIndexed(comments) { index, note ->
                Card(Modifier.fillMaxWidth()) {
                    Column(Modifier.padding(Tokens.Space.xl), verticalArrangement = Arrangement.spacedBy(Tokens.Space.m)) {
                        Text(note.path, style = MaterialTheme.typography.titleMedium)
                        Text("${note.range} · ${note.source}", style = MaterialTheme.typography.bodySmall)
                        ReviewCode(note.code)
                        Text(note.text)
                        val offset = comments.take(index).sumOf { it.images.size }
                        note.images.forEachIndexed { i, jpeg -> ReviewThumbnail(jpeg, offset + i + 1) }
                        Row {
                            TextButton(onClick = { editing = index }, enabled = !session.sending) { Text("Edit") }
                            TextButton(onClick = { session.comments = comments.filterIndexed { i, _ -> i != index } }, enabled = !session.sending) {
                                Text("Remove", color = MaterialTheme.colorScheme.error)
                            }
                        }
                    }
                }
            }
        }
        Column(Modifier.padding(Tokens.Space.xl), horizontalAlignment = Alignment.CenterHorizontally,
            verticalArrangement = Arrangement.spacedBy(Tokens.Space.m)) {
            session.error?.let { Text(it, color = MaterialTheme.colorScheme.error) }
            val draft = ChatDrafts[session.pane]
            if (!draft.isEmpty) {
                Text("Your draft stays unsent", style = MaterialTheme.typography.titleSmall)
                if (draft.text.isNotBlank()) Text(draft.text, style = MaterialTheme.typography.bodySmall,
                    maxLines = 1, overflow = TextOverflow.Ellipsis)
            }
            SheprdButton(if (session.sending) session.delivery else "Send to this chat", send, Modifier.fillMaxWidth(),
                icon = Icons.Rounded.ArrowUpward, enabled = comments.isNotEmpty() && !session.sending)
            Text("One prompt, visible to this chat. Nothing posts to GitHub.", style = MaterialTheme.typography.bodySmall)
        }
    }
    editing?.let { index ->
        ReviewEditor(session, comments[index], index, onClose = { editing = null }) { session.save(it, index) }
    }
}

@Composable
internal fun ReviewCode(code: String) {
    Text(code, Modifier.fillMaxWidth().background(MaterialTheme.colorScheme.surfaceContainerLow, RoundedCornerShape(Tokens.Radius.sm))
        .horizontalScroll(rememberScrollState()).padding(Tokens.Space.l), fontFamily = LocalCodeFontFamily.current, fontSize = 13.sp)
}

@Composable
internal fun ReviewFilter(
    hidden: Boolean, tests: Int, pending: Int, visible: List<ChangedFile>, total: Int, change: (Boolean) -> Unit,
) {
    Column {
        Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically) {
            Text("Hide test files", Modifier.weight(1f))
            Switch(hidden, change, Modifier.semantics { contentDescription = "Hide test files" })
        }
        if (hidden) {
            Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically) {
                Text("$tests hidden · $pending pending", Modifier.weight(1f))
                TextButton(onClick = { change(false) }) { Text("Show all") }
            }
            if (visible.isEmpty()) {
                Text("All listed files are test files.")
            } else {
                val counts = if (visible.all { it.added != null && it.removed != null }) {
                    " · +${visible.sumOf { it.added ?: 0 }} −${visible.sumOf { it.removed ?: 0 }}"
                } else ""
                Text("${visible.size} of $total files shown$counts", style = MaterialTheme.typography.bodySmall)
            }
        }
    }
}
