package org.sheprd.remote.ui.workspaces

import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.itemsIndexed
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Modifier
import androidx.compose.ui.focus.FocusManager
import androidx.compose.ui.input.key.*
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalFocusManager
import androidx.compose.ui.text.*
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.text.input.TextFieldValue
import androidx.compose.ui.unit.sp
import java.io.File
import java.util.UUID
import kotlinx.coroutines.*
import org.sheprd.model.*
import org.sheprd.remote.data.*
import org.sheprd.remote.ui.DetailRoute
import org.sheprd.remote.ui.components.VideoActivity
import org.sheprd.remote.ui.design.Tokens
import org.sheprd.remote.ui.library.LibraryWords

@Composable
internal fun SourceSelection(count: Int, selection: IntRange?, choose: (IntRange) -> Unit) {
    var showing by remember { mutableStateOf(false) }
    TextButton(onClick = { showing = true }) {
        Text(if (selection == null) "Select lines" else "Lines " + selection.first + "–" + selection.last)
    }
    if (showing) {
        var first by remember { mutableStateOf(selection?.first?.toString().orEmpty()) }
        var last by remember { mutableStateOf(selection?.last?.toString().orEmpty()) }
        val start = first.toIntOrNull() ?: 0
        val end = if (last.isBlank()) start else last.toIntOrNull() ?: 0
        AlertDialog(onDismissRequest = { showing = false }, title = { Text("Go to line or select a range") },
            text = {
                Column {
                    Text("Choose lines between 1 and $count")
                    OutlinedTextField(first, { first = it }, label = { Text("First line") }, singleLine = true)
                    OutlinedTextField(last, { last = it }, label = { Text("Last line (optional)") }, singleLine = true)
                }
            },
            confirmButton = { TextButton({ choose(start..end); showing = false }, enabled = start in 1..count && end in start..count) { Text("Show") } },
        )
    }
}

@Composable
internal fun EditorKeys(perform: (String) -> Unit) {
    Row(Modifier.horizontalScroll(rememberScrollState())) {
        listOf("Undo", "Redo", "Tab", "←", "→", "Hide").forEach { name ->
            TextButton({ perform(name) }, contentPadding = PaddingValues(Tokens.Space.xs),
                modifier = Modifier.sizeIn(minWidth = Tokens.Size.tapTargetAndroid)) { Text(name) }
        }
    }
}

private val syntax = Regex("""//.*|".*?"|\b(?:func|fun|fn|let|class|struct|if|else|return|var|const|import|export|function|def|pub|type|true|false|async|await)\b|\b[0-9]+\b""")

@Composable
private fun highlighted(line: String): AnnotatedString {
    val colors = MaterialTheme.colorScheme
    return remember(line, colors) {
        buildAnnotatedString {
            append(line)
            if (line.length < 4096) syntax.findAll(line).forEach {
                addStyle(SpanStyle(color = if (it.value.first().isLetter()) colors.primary else colors.secondary),
                    it.range.first, it.range.last + 1)
            }
        }
    }
}

@Composable
private fun ColumnScope.SourceReader(lines: List<String>, initial: IntRange?, attach: ((IntRange?, String?) -> Unit)?,  onAsk: (IntRange, String) -> Unit) {
    var selection by remember(initial) { mutableStateOf(initial) }
    var anchor by remember(initial) { mutableStateOf(initial?.takeIf { it.first == it.last }?.first) }
    val scroll = rememberLazyListState()
    LaunchedEffect(selection) { selection?.let { scroll.scrollToItem(it.first - 1) } }
    LazyColumn(Modifier.weight(1f).fillMaxWidth().horizontalScroll(rememberScrollState()), state = scroll) {
        itemsIndexed(lines) { i, line ->
            val n = i + 1
            val selected = selection?.contains(n) == true
            Row(Modifier.fillParentMaxWidth()
                .background(if (selected) MaterialTheme.colorScheme.primaryContainer else MaterialTheme.colorScheme.surface)
                .clickable(onClickLabel = "Select line $n") {
                    selection = anchor?.let { minOf(it, n)..maxOf(it, n) } ?: (n..n)
                    anchor = if (anchor == null) n else null
                }.padding(vertical = Tokens.Space.xs)) {
                Text(n.toString().padStart(5) + "  ", fontFamily = FontFamily.Monospace, fontSize = 13.sp,
                    color = MaterialTheme.colorScheme.onSurfaceVariant)
                Text(highlighted(line), fontFamily = FontFamily.Monospace, fontSize = 13.sp, softWrap = false)
            }
        }
    }
    val range = selection
    val excerpt = range?.let { WorktreeDocument.excerpt(lines, it) }
    if (attach != null) {
        Row {
            TextButton({ attach(null, null) }) { Text("Add path") }
            if (range != null && excerpt != null) Button({ attach(range, excerpt) }) { Text("Add lines to draft") }
        }
    }
    if (range != null && excerpt == null) Text("Select up to 100 lines and 8 KiB.")
    Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.SpaceBetween) {
        SourceSelection(lines.size, selection) { selection = it; anchor = null }
        if (range != null) {
            TextButton({ selection = null; anchor = null }) { Text("Clear") }
            Button({ if (excerpt != null) onAsk(range, excerpt) }, enabled = excerpt != null) { Text("Ask agent") }
        }
    }
}

internal typealias AttachSource = (WorktreeDocument, IntRange?, String?) -> Unit

private class EditBuffer(text: String) {
    var value by mutableStateOf(TextFieldValue(text))
    private val undo = ArrayDeque<TextFieldValue>()
    private val redo = ArrayDeque<TextFieldValue>()

    fun change(next: TextFieldValue) {
        if (next.text != value.text) {
            undo.addLast(value.copy(composition = null))
            if (undo.size > 20) undo.removeFirst()
            redo.clear()
        }
        value = next
    }

    fun key(name: String, focus: FocusManager) {
        val pos = value.selection.min
        when (name) {
            "Undo" -> undo.removeLastOrNull()?.let { redo.addLast(value); value = it }
            "Redo" -> redo.removeLastOrNull()?.let { undo.addLast(value); value = it }
            "Tab" -> change(TextFieldValue(value.text.replaceRange(pos, value.selection.max, "\t"), TextRange(pos + 1)))
            "Hide" -> focus.clearFocus()
            else -> {
                val delta = if (name == "←") -1 else 1
                val at = if (pos + delta in 0..value.text.length) Character.offsetByCodePoints(value.text, pos, delta) else pos
                value = value.copy(selection = TextRange(at))
            }
        }
    }
}

@Composable
internal fun SourceScreen(
    fleet: FleetController,
    route: DetailRoute.Files,
    store: FileDraftStore,
    id: String,
    chats: List<Home.ChatRow>,
    attach: AttachSource? = null,
    workspaceCwd: String? = null,
) {
    val context = LocalContext.current
    var activeRoute by remember(route) { mutableStateOf(route) }
    val activeId = if (activeRoute.checkout.isNotEmpty()) activeRoute.key.workspace + "\u0000" + activeRoute.checkout else id
    val path = activeRoute.path ?: activeRoute.absolutePath.orEmpty()
    val scope = rememberCoroutineScope()
    val focus = LocalFocusManager.current
    var document by remember(route) { mutableStateOf<WorktreeDocument?>(null) }
    var lines by remember(route) { mutableStateOf(emptyList<String>()) }
    var previous by remember(route) { mutableStateOf<String?>(null) }
    var showPrevious by remember(route) { mutableStateOf(false) }
    var offered by remember(route) { mutableStateOf<WorktreeDraft?>(null) }
    var buffer by remember(route) { mutableStateOf<EditBuffer?>(null) }
    var issue by remember(route) { mutableStateOf<String?>(null) }
    var progress by remember(route) { mutableStateOf<String?>("Opening file") }
    var retry by remember(route) { mutableIntStateOf(0) }
    var deleted by remember(route) { mutableStateOf(false) }
    var latest by remember(route) { mutableStateOf<WorktreeDocument?>(null) }
    var comparing by remember(route) { mutableStateOf(false) }
    var discard by remember(route) { mutableStateOf(false) }
    var naming by remember(route) { mutableStateOf(false) }
    var asking by remember(route) { mutableStateOf<Pair<IntRange, String>?>(null) }
    var dirtyError by remember(route) { mutableStateOf(false) }
    var persisting by remember(route) { mutableStateOf<Job?>(null) }
    val writes = remember(route) { SupervisorJob() }
    val draftScope = remember(route) { CoroutineScope(writes + Dispatchers.IO) }

    suspend fun install(file: WorktreeDocument) {
        lines = withContext(Dispatchers.Default) { file.text.split('\n') }
        document = file
    }
    LaunchedEffect(route, retry) {
        issue = null
        latest = null
        deleted = false
        progress = "Opening file"
        try {
            val current = if (route.checkout.isEmpty()) {
                val probed = fleet.files(route.key, FileQuery("probe", route.branch))
                val probedRoot = probed.root
                val resolvedPath = when {
                    route.absolutePath != null && probedRoot != null ->
                        FileLink.relativeToRoot(route.absolutePath, probedRoot) ?: throw FileIssue("denied")
                    route.path != null && probedRoot != null && workspaceCwd != null ->
                        FileLink.relativeFromCwd(route.path, workspaceCwd, probedRoot) ?: route.path
                    else -> route.path ?: throw FileIssue("denied")
                }
                route.copy(checkout = probed.checkout, path = resolvedPath).also { activeRoute = it }
            } else {
                route.also { activeRoute = it }
            }
            val targetPath = current.path ?: throw FileIssue("denied")
            if (VideoSource.isFile(targetPath)) {
                progress = "Downloading video…"
                val (client, token) = fleet.sessionFor(current.key.device)
                val cache = fleet.repository.cache
                val ext = targetPath.substringAfterLast('.', "mp4")
                val file = File(cache.shared, UUID.randomUUID().toString() + "-video." + ext)
                cache.hold(file, handoff = true).use {
                    client.downloadWorkspaceVideo(current.key.workspace, current.query("video"), file, token) { read, total ->
                        progress = LibraryWords.progress(read, total)
                    }
                    ensureActive()
                    VideoActivity.open(context, file)
                }
                issue = "Opened video player."
            } else {
                val currentId = current.key.workspace + "\u0000" + current.checkout
                offered = store.load(currentId)[targetPath]
                install(fleet.files(current.key, current.query("read")).document ?: throw FileIssue("io"))
            }
        } catch (e: CancellationException) {
            throw e
        } catch (e: Exception) {
            deleted = (e as? FileIssue)?.code == "deleted"
            issue = e.message
        } finally { progress = null }
    }
    fun persist(now: Boolean) {
        val base = document ?: return
        val text = buffer?.value?.text ?: return
        persisting?.cancel()
        val reference = previous
        persisting = draftScope.launch {
            if (!now) delay(250)
            try {
                store.update(activeId, base.path, if (text == base.text && reference == null) null else WorktreeDraft(base, text, reference))
                dirtyError = false
            } catch (e: CancellationException) { throw e } catch (_: Exception) { dirtyError = true }
        }
    }
    DisposableEffect(route) {
        onDispose {
            if (progress == null) persist(true)
            writes.complete()
        }
    }
    LaunchedEffect(buffer?.value?.text, document?.revision) { persist(false) }

    fun save(destination: String = "") {
        val base = document ?: return
        val text = buffer?.value?.text ?: return
        if (progress != null || (destination.isEmpty() && text == base.text)) return
        progress = "Checking and saving"
        issue = null
        persist(true)
        scope.launch {
            try {
                val request = activeRoute.query(if (destination.isEmpty()) "save" else "copy").copy(
                    path = base.path, revision = base.revision, text = text, destination = destination,
                    crlf = base.crlf, bom = base.bom,
                )
                val saved = fleet.files(activeRoute.key, request).document ?: throw FileIssue("io")
                persisting?.join()
                buffer = null
                previous = null
                latest = null
                deleted = false
                install(saved)
                issue = "Saved on the computer"
                store.update(activeId, base.path, null)
            } catch (e: CancellationException) {
                throw e
            } catch (e: Exception) {
                issue = e.message
                deleted = (e as? FileIssue)?.code == "deleted"
                if ((e as? FileIssue)?.code == "conflict") {
                    latest = runCatching { fleet.files(activeRoute.key, activeRoute.query("read").copy(path = base.path)).document }.getOrNull()
                    comparing = latest != null
                }
            } finally { progress = null }
        }
    }

    val doc = document
    val edit = buffer
    Column(Modifier.fillMaxSize().padding(horizontal = Tokens.Space.m)) {
        Text(doc?.path ?: path, style = MaterialTheme.typography.labelMedium)
        progress?.let { LinearProgressIndicator(); Text(it) }
        issue?.let { Text(it) }
        if (dirtyError) Text("Couldn’t protect draft. Keep this screen open.", color = MaterialTheme.colorScheme.error)
        offered?.let { draft ->
            Row {
                TextButton({
                    latest = doc?.takeIf { it.revision != draft.base.revision }
                    document = draft.base
                    previous = draft.previous
                    buffer = EditBuffer(draft.text)
                    offered = null
                }, enabled = progress == null) { Text("Resume draft") }
                TextButton({ discard = true }) { Text("Discard draft") }
            }
        }
        if (doc == null && progress == null) TextButton({ retry++ }) { Text("Retry") }
        if (doc != null) {
            Row(Modifier.horizontalScroll(rememberScrollState())) {
                Text("UTF-8" + (if (doc.bom) " BOM" else "") + (if (doc.crlf) " · CRLF" else " · LF"))
                if (!doc.editable) Text(" · Read only")
                else if (edit == null && offered == null) TextButton({ buffer = EditBuffer(doc.text) }) { Text("Edit") }
                if (edit != null && progress == null) {
                    if (latest != null) TextButton({ comparing = true }) { Text("Compare versions") }
                    if (!deleted && latest == null) Button({ save() }, enabled = edit.value.text != doc.text) { Text("Save") }
                    TextButton({ naming = true }) { Text("Save a copy") }
                    TextButton({ discard = true }) { Text("Discard") }
                }
            }
            if (edit == null) {
                val n = activeRoute.line?.takeIf { it in 1..lines.size && (activeRoute.expectedHash == null || sourceHash(lines[it - 1]) == activeRoute.expectedHash) }
                if (n == null && activeRoute.line != null) Text("Source changed. Select the current lines.")
                val initialRange = n?.let { start ->
                    val end = activeRoute.endLine?.coerceIn(start, lines.size) ?: start
                    start..end
                }
                SourceReader(lines, initialRange, attach?.let { add -> { range, text -> add(doc, range, text) } }) { range, text -> asking = range to text }
            } else {
                if (previous != null) TextButton({ showPrevious = true }) { Text("View previous draft") }
                Text(if (edit.value.text == doc.text) "Unchanged" else "Unsaved draft", style = MaterialTheme.typography.labelSmall)
                OutlinedTextField(
                    value = edit.value, onValueChange = edit::change, enabled = progress == null,
                    modifier = Modifier.weight(1f).fillMaxWidth().onPreviewKeyEvent {
                        if (it.type != KeyEventType.KeyDown || progress != null) return@onPreviewKeyEvent false
                        when {
                            it.key == Key.Tab -> edit.key("Tab", focus)
                            it.isCtrlPressed && it.key == Key.S && latest == null && !deleted -> save()
                            it.isCtrlPressed && it.key == Key.Z -> edit.key(if (it.isShiftPressed) "Redo" else "Undo", focus)
                            else -> return@onPreviewKeyEvent false
                        }
                        true
                    },
                    textStyle = MaterialTheme.typography.bodyMedium.copy(fontFamily = FontFamily.Monospace),
                    keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Text, autoCorrectEnabled = false),
                )
                if (progress == null) EditorKeys { edit.key(it, focus) }
            }
            asking?.let { (range, text) -> AskAboutSource(fleet, activeRoute, doc, range, text, chats) { asking = null } }
        }
    }

    if (showPrevious) AlertDialog(
        onDismissRequest = { showPrevious = false }, title = { Text("Previous draft") },
        text = {
            SelectionContainer {
                Text(previous.orEmpty(), Modifier.verticalScroll(rememberScrollState()), fontFamily = FontFamily.Monospace)
            }
        },
        confirmButton = { TextButton({ showPrevious = false }) { Text("Done") } },
    )
    if (comparing) AlertDialog(
        onDismissRequest = { comparing = false }, title = { Text("Compare versions") },
        text = {
            Column(Modifier.verticalScroll(rememberScrollState())) {
                listOf("Original" to doc?.text, "Computer now" to latest?.text, "Your draft" to edit?.value?.text).forEach { (title, text) ->
                    Text(title, style = MaterialTheme.typography.titleSmall)
                    Text(text.orEmpty(), fontFamily = FontFamily.Monospace)
                }
            }
        },
        confirmButton = {
            TextButton({
                previous = edit?.value?.text
                buffer = EditBuffer(latest?.text.orEmpty())
                document = latest
                latest = null
                comparing = false
                issue = "Latest version loaded. Reapply the edits you want to keep."
            }, enabled = latest?.editable == true) { Text("Reapply manually to latest") }
        },
        dismissButton = { TextButton({ comparing = false }) { Text("Keep editing") } },
    )
    if (discard) AlertDialog(
        onDismissRequest = { discard = false }, title = { Text("Discard local draft?") },
        confirmButton = {
            TextButton({
                discard = false
                scope.launch {
                    persisting?.cancelAndJoin()
                    try {
                        store.update(activeId, doc?.path ?: path, null)
                        buffer = null
                        previous = null
                        offered = null
                        document = null
                        retry++
                    } catch (e: Exception) { issue = e.message }
                }
            }) { Text("Discard draft") }
        },
        dismissButton = { TextButton({ discard = false }) { Text("Cancel") } },
    )
    if (naming) {
        var name by remember { mutableStateOf("") }
        AlertDialog(onDismissRequest = { naming = false }, title = { Text("Save a separate copy") },
            text = { OutlinedTextField(name, { name = it }, label = { Text("New filename") }, singleLine = true) },
            confirmButton = { TextButton({ naming = false; save(name) }, enabled = name.isNotBlank()) { Text("Save copy") } })
    }
}
