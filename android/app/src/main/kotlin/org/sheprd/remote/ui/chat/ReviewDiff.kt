package org.sheprd.remote.ui.chat

import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.PickVisualMediaRequest
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.Image
import androidx.compose.foundation.background
import androidx.compose.ui.graphics.ImageBitmap
import androidx.compose.ui.graphics.asImageBitmap
import androidx.compose.ui.platform.LocalContext
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import org.sheprd.remote.system.prepareSharedImage
import androidx.compose.foundation.clickable
import androidx.compose.foundation.gestures.detectDragGestures
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.itemsIndexed
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.rounded.ArrowBack
import androidx.compose.material.icons.rounded.*
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.semantics.selected
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import kotlin.math.roundToInt
import org.sheprd.model.DiffLine
import org.sheprd.model.ReviewComment
import org.sheprd.remote.ui.design.SheprdButton
import org.sheprd.remote.ui.design.Tokens
import org.sheprd.remote.ui.theme.LocalCodeFontFamily
import org.sheprd.remote.ui.theme.SheprdColors

@OptIn(ExperimentalMaterial3Api::class)
@Composable
internal fun ReviewDiff(session: ReviewSession, canWrite: () -> Boolean = { false }) {
    val file = session.file
    val path = session.path.orEmpty()
    var start by rememberSaveable(path) { mutableStateOf<Int?>(null) }
    var end by rememberSaveable(path) { mutableStateOf<Int?>(null) }
    var pending by rememberSaveable(path) { mutableStateOf("") }
    var quoting by rememberSaveable(path) { mutableStateOf(false) }
    var editor by rememberSaveable(path) { mutableStateOf(false) }
    var invalid by rememberSaveable(path) { mutableStateOf(false) }
    val selection = remember(file, start, end) {
        file?.let { ReviewComment.select(it, session.source, start ?: -1, end ?: -1) }
    }
    fun clear() {
        start = null
        end = null
        pending = ""
        session.adjustedImages = emptyList()
        invalid = false
    }
    fun select(anchor: Int, line: Int) {
        if (file == null) return
        invalid = ReviewComment.select(file, session.source, anchor, line) == null
        if (!invalid) { start = anchor; end = line }
    }
    Column {
        TopAppBar(
            title = { Text(path.substringAfterLast('/'), maxLines = 1, overflow = TextOverflow.Ellipsis) },
            navigationIcon = {
                IconButton(onClick = session::back) { Icon(Icons.AutoMirrored.Rounded.ArrowBack, "Back to files") }
            },
            actions = {
                if (session.comments.isNotEmpty()) {
                    TextButton(onClick = { session.preview = true }) {
                        Icon(Icons.Rounded.ChatBubbleOutline, "Review comments")
                        Text(" ${session.comments.size}")
                    }
                }
            },
        )
        Text("$path · ${session.source}", Modifier.padding(horizontal = Tokens.Space.xl, vertical = Tokens.Space.m),
            style = MaterialTheme.typography.bodySmall)
        if (file == null) {
            Text(session.fileError ?: "Loading diff…", Modifier.padding(Tokens.Space.xl))
            return@Column
        }
        file.note?.let { Text(it, Modifier.padding(Tokens.Space.l)) }
        BoxWithConstraints(Modifier.weight(1f).fillMaxWidth().background(SheprdColors.TerminalBackground)) {
            val viewport = maxWidth
            LazyColumn(Modifier.fillMaxSize().horizontalScroll(rememberScrollState())) {
                itemsIndexed(file.lines) { index, line ->
                    val active = start?.let { a -> end?.let { b -> index in minOf(a,b)..maxOf(a,b) } } == true
                    val handle = index == start || index == end
                    val selectable = line.kind != DiffLine.Kind.HUNK && line.kind != DiffLine.Kind.META
                    val bg = when {
                        active -> Color(0xFF193960)
                        line.kind == DiffLine.Kind.HUNK -> Color(0xFF1A2A42)
                        line.kind == DiffLine.Kind.ADDED -> Color(0xFF133A23)
                        line.kind == DiffLine.Kind.REMOVED -> Color(0xFF44181E)
                        else -> Color.Transparent
                    }
                    val fg = when {
                        active -> Color(0xFFE0EEFF)
                        line.kind == DiffLine.Kind.HUNK -> Color(0xFF79C0FF)
                        line.kind == DiffLine.Kind.ADDED -> Color(0xFF7EE787)
                        line.kind == DiffLine.Kind.REMOVED -> Color(0xFFFF7B72)
                        else -> SheprdColors.TerminalForeground
                    }
                    Row(Modifier.widthIn(min = viewport).background(bg).heightIn(min = if (selectable) Tokens.Size.tapTargetAndroid else 32.dp)
                        .semantics { selected = active }.clickable(enabled = selectable) { select(start ?: index, index) },
                        verticalAlignment = Alignment.CenterVertically) {
                        Box(Modifier.width(24.dp), contentAlignment = Alignment.Center) {
                            if (handle) {
                                val step = with(LocalDensity.current) { Tokens.Size.tapTargetAndroid.toPx() }
                                Box(Modifier.fillMaxWidth().height(Tokens.Size.tapTargetAndroid).pointerInput(start, end, step) {
                                    var offset = 0f
                                    detectDragGestures(onDragStart = { offset = 0f }, onDragEnd = {
                                        val other = if (index == start) end else start
                                        select(other ?: index, (index + (offset / step).roundToInt()).coerceIn(file.lines.indices))
                                    }) { change, drag -> change.consume(); offset += drag.y }
                                }, contentAlignment = Alignment.Center) {
                                    Box(Modifier.size(Tokens.Space.l).background(Color(0xFF8AB4F8), CircleShape))
                                }
                            }
                        }
                        if (selectable) {
                            val old = line.old?.toString().orEmpty().padStart(3)
                            val new = line.new?.toString().orEmpty().padStart(3)
                            Text("$old $new ${line.mark} ", fontFamily = LocalCodeFontFamily.current, fontSize = 13.sp, color = fg)
                        }
                        Text(line.text, fontFamily = LocalCodeFontFamily.current,
                            color = fg, fontSize = 13.sp, softWrap = false)
                    }
                }
            }
        }
        if (invalid) Text("Select up to 100 lines and 32 KB in one hunk.", color = MaterialTheme.colorScheme.error)
        if (selection != null) {
            Text(selection.range, Modifier.align(Alignment.CenterHorizontally))
            Row(Modifier.fillMaxWidth().padding(Tokens.Space.l), verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.SpaceBetween) {
                TextButton(onClick = ::clear) { Text("Clear") }
                TextButton(onClick = { quoting = true }, enabled = pending.isEmpty() && session.adjustedImages.isEmpty()) { Text("Quote") }
                SheprdButton("Comment", { editor = true })
            }
            if (quoting) {
                QuotePreview(session, selection, canWrite) { quoting = false }
            }
            if (editor) {
                ReviewEditor(session, selection.copy(text = pending, images = session.adjustedImages),
                    onClose = { editor = false }, adjust = { pending = it.text; session.adjustedImages = it.images }) {
                    session.save(it).also { saved -> if (saved) clear() }
                }
            }
        } else if (file.lines.isNotEmpty()) {
            Text("Tap the first and last lines to select code.", Modifier.padding(Tokens.Space.xl))
        }
    }
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
internal fun ReviewEditor(
    session: ReviewSession,
    comment: ReviewComment,
    index: Int? = null,
    onClose: () -> Unit,
    adjust: ((ReviewComment) -> Unit)? = null,
    save: (ReviewComment) -> Boolean,
) {
    var text by rememberSaveable { mutableStateOf(comment.text) }
    var tooLarge by remember { mutableStateOf(false) }
    val context = LocalContext.current
    val scope = rememberCoroutineScope()
    val images = session.editingImages ?: comment.images
    val offset = session.comments.take(index ?: session.comments.size).sumOf { it.images.size }
    val others = session.comments.filterIndexed { i, _ -> i != index }.sumOf { it.images.size }
    var preparing by remember { mutableStateOf(false) }
    var failure by remember { mutableStateOf<String?>(null) }
    val picker = rememberLauncherForActivityResult(ActivityResultContracts.PickVisualMedia()) { uri ->
        if (uri != null) {
            preparing = true
            failure = null
            scope.launch {
                try {
                    val jpeg = prepareSharedImage(context, uri)?.jpegBytes
                    if (jpeg == null || jpeg.size !in 1..ReviewComment.IMAGE_BYTES) {
                        failure = "Could not prepare this image. Choose another."
                    } else {
                        session.editingImages = images + listOf(jpeg)
                    }
                } finally {
                    preparing = false
                }
            }
        }
    }
    fun close() {
        session.editingImages = null
        onClose()
    }
    val edited = comment.copy(text = text, images = images)
    ModalBottomSheet(onDismissRequest = ::close, sheetState = rememberModalBottomSheetState(skipPartiallyExpanded = true)) {
        Column(Modifier.fillMaxWidth().imePadding().verticalScroll(rememberScrollState()).padding(Tokens.Space.xl),
            verticalArrangement = Arrangement.spacedBy(Tokens.Space.l)) {
            Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.SpaceBetween) {
                IconButton(onClick = ::close) { Icon(Icons.Rounded.Close, "Cancel") }
                Text(comment.range, style = MaterialTheme.typography.titleMedium)
                if (adjust != null) TextButton(onClick = { adjust(edited); close() }, enabled = !preparing) { Text("Adjust") }
            }
            Text(comment.path, style = MaterialTheme.typography.bodySmall)
            Box(Modifier.heightIn(max = 150.dp).verticalScroll(rememberScrollState())) { ReviewCode(comment.code) }
            OutlinedTextField(text, { text = it; tooLarge = false }, Modifier.fillMaxWidth(), minLines = 3, maxLines = 8,
                label = { Text("Comment") })
            images.forEachIndexed { i, bytes ->
                ReviewThumbnail(bytes, offset + i + 1) {
                    TextButton(onClick = { session.editingImages = images.filterIndexed { j, _ -> j != i } },
                        enabled = !preparing) { Text("Remove") }
                }
            }
            when {
                preparing -> Text("Preparing image…")
                others + images.size >= ReviewComment.IMAGE_LIMIT -> Text("Four images per review. Remove one to add another.")
                else -> TextButton(onClick = {
                    picker.launch(PickVisualMediaRequest(ActivityResultContracts.PickVisualMedia.ImageOnly))
                }) { Text("Add image") }
            }
            failure?.let { Text(it, color = MaterialTheme.colorScheme.error) }
            Text("Images upload when you send the review.", style = MaterialTheme.typography.bodySmall)
            if (tooLarge) Text("Shorten your review or remove a comment. Limit 32 comments and 128 KB.", color = MaterialTheme.colorScheme.error)
            SheprdButton(if (adjust == null) "Save changes" else "Add comment", {
                if (save(edited)) close() else tooLarge = true
            }, Modifier.fillMaxWidth(), enabled = !preparing && text.isNotBlank())
        }
    }
}

@Composable
internal fun ReviewThumbnail(bytes: ByteArray, number: Int, action: @Composable () -> Unit = {}) {
    val thumbnail by produceState<ImageBitmap?>(null, bytes) {
        value = withContext(Dispatchers.Default) { decodePicture(bytes, 160)?.asImageBitmap() }
    }
    Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(Tokens.Space.m)) {
        thumbnail?.let { Image(it, null, Modifier.size(56.dp)) }
        Text("Image $number · ${bytes.size / 1024} KB", Modifier.weight(1f), style = MaterialTheme.typography.bodySmall)
        action()
    }
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
private fun QuotePreview(session: ReviewSession, note: ReviewComment, canWrite: () -> Boolean, close: () -> Unit) {
    val draft = ChatDrafts[session.pane]
    var failure by remember { mutableStateOf<String?>(null) }
    ModalBottomSheet(onDismissRequest = close, sheetState = rememberModalBottomSheetState(skipPartiallyExpanded = true)) {
        Column(Modifier.fillMaxWidth().verticalScroll(rememberScrollState()).padding(Tokens.Space.xl),
            verticalArrangement = Arrangement.spacedBy(Tokens.Space.l)) {
            Row(verticalAlignment = Alignment.CenterVertically) {
                Text("Quote to draft", Modifier.weight(1f), style = MaterialTheme.typography.titleMedium)
                TextButton(onClick = close) { Text("Cancel") }
            }
            Text("Current draft · ${draft.images.size} photos", style = MaterialTheme.typography.labelLarge)
            Text(draft.text.ifEmpty { "Empty draft" }, maxLines = 4, overflow = TextOverflow.Ellipsis)
            Text("${note.path} · ${note.source} · ${note.range}", style = MaterialTheme.typography.labelLarge)
            Box(Modifier.heightIn(max = 180.dp).verticalScroll(rememberScrollState())) { ReviewCode(note.code) }
            Text("Only the selected code is added. Photos and pending comments stay in place. Nothing is sent.",
                style = MaterialTheme.typography.bodySmall)
            failure?.let { Text(it, color = MaterialTheme.colorScheme.error) }
            SheprdButton("Append to draft", {
                val current = ChatDrafts[session.pane]
                val next = note.appendingQuote(current.text)
                when {
                    !canWrite() -> failure = "The chat changed. Reopen the review."
                    current != draft -> failure = "Draft changed. Check it before appending."
                    next == null -> failure = "Shorten the draft or select fewer lines. Limit 256 KiB."
                    else -> {
                        ChatDrafts.update(session.pane) { it.copy(text = next) }
                        close()
                        session.closeReview()
                    }
                }
            }, Modifier.fillMaxWidth())
        }
    }
}
