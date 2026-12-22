package org.sheprd.remote.ui.terminal

import android.content.ClipData
import android.content.ClipboardManager
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.PickVisualMediaRequest
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.ExperimentalFoundationApi
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.isImeVisible
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.lazy.LazyRow
import androidx.compose.foundation.lazy.items
import androidx.compose.material3.FilterChip
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.SideEffect
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.layout.onSizeChanged
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.unit.dp
import androidx.compose.ui.viewinterop.AndroidView
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.compose.LifecycleEventEffect
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.distinctUntilChanged
import kotlinx.coroutines.flow.map
import kotlinx.coroutines.launch
import org.sheprd.model.PaneKey
import org.sheprd.remote.data.FleetController
import org.sheprd.remote.ui.chat.Dictation
import org.sheprd.remote.ui.chat.rememberDictation
import org.sheprd.model.AppAppearance
import org.sheprd.remote.ui.theme.SheprdTheme
import org.sheprd.terminal.TermDictation
import org.sheprd.terminal.TermGeometry

/**
 * Terminal A (iOS `TerminalScreen`): the pane's screen full bleed as a cell
 * grid, fit to the width and pinched larger or smaller, sized to this phone,
 * with the two key rows docked above the keyboard; paste, long text,
 * pictures, and files in the header, the tab's other panes as chips, and the
 * Sheprd actions. Always dark, as a terminal is.
 */
@OptIn(ExperimentalLayoutApi::class, ExperimentalFoundationApi::class)
@Composable
fun TerminalScreen(
    fleet: FleetController,
    key: PaneKey,
    title: String,
    showBack: Boolean = true,
    onBack: () -> Unit,
    onSwitchPane: (PaneKey, String) -> Unit,
    onOpenConvertedChat: (PaneKey, String) -> Unit,
) {
    val settings by fleet.settings.collectAsState()
    SheprdTheme(appearance = AppAppearance.DARK, appFont = settings.appFont, textSize = settings.textSize) {
        val termItem by remember(key) {
            fleet.state
                .map { state ->
                    state.terminalItems.firstOrNull {
                        it.computer.device == key.device && it.terminal.panes.any { p -> p.pane == key.pane }
                    }
                }
                .distinctUntilChanged()
        }.collectAsState(initial = null)
        val termFlow = remember(key) { fleet.observeTerm(key) }
        val termState by termFlow.collectAsState()
        val scope = rememberCoroutineScope()
        val context = LocalContext.current
        val density = LocalDensity.current.density
        val typing = remember(key) { TermTyping.forPane(key) { TermTyping(send = { input, current -> fleet.sendTerm(key, input, current) }) } }
        val viewport = remember(key) { TermViewport(TermFont(), density) }
        var inputView by remember { mutableStateOf<TermInputView?>(null) }
        var problem by remember { mutableStateOf<String?>(null) }
        var uploading by remember { mutableStateOf<String?>(null) }
        var room by remember { mutableStateOf(0 to 0) }
        val keyboardShown = WindowInsets.isImeVisible

        DisposableEffect(key) {
            onDispose { fleet.closeTerm(key) }
        }
        TermTypingLink(fleet, key, termFlow, typing, locks = settings.requireBiometricLock)
        SideEffect { viewport.termSize = termState.size }

        // The room the screen has sets the terminal's size; it settles first,
        // so a keyboard sliding in resizes once.
        LaunchedEffect(room) {
            delay(TermGeometry.SETTLE_MS)
            val (width, height) = room
            TermGeometry.termSize(width / density, height / density, viewport.font.cellRatio, viewport.font.lineRatio)
                ?.let { fleet.sizeTerm(key, it) }
        }

        fun paste() {
            val clip = context.getSystemService(ClipboardManager::class.java)?.primaryClip
            val text = clip?.takeIf { it.itemCount > 0 }?.getItemAt(0)?.coerceToText(context)?.toString()
            if (!text.isNullOrEmpty()) typing.paste(text)
        }

        fun copy(text: String) {
            context.getSystemService(ClipboardManager::class.java)?.setPrimaryClip(ClipData.newPlainText("Terminal", text))
        }

        fun toggleKeyboard() {
            val view = inputView ?: return
            if (keyboardShown) view.hideKeyboard() else view.showKeyboard()
        }

        // Dictation pastes what was heard once it stops, leaving Return to the
        // person so a misheard command never runs. Leaving cancels the paste.
        var heard by remember { mutableStateOf("") }
        var pasteHeard by remember { mutableStateOf(false) }
        val (dictation, startDictation) = rememberDictation(
            key = key,
            draft = { "" },
            onDraft = { heard = it },
            onError = { problem = it },
        )
        LaunchedEffect(dictation.phase) {
            if (dictation.phase == Dictation.Phase.IDLE && pasteHeard) {
                pasteHeard = false
                TermDictation.pasted(heard)?.let { typing.paste(it) }
                heard = ""
            }
        }
        LifecycleEventEffect(Lifecycle.Event.ON_STOP) { pasteHeard = false }
        val dictationState = TermDictationState(
            active = dictation.active,
            listening = dictation.phase == Dictation.Phase.LISTENING,
            finishing = dictation.phase == Dictation.Phase.FINISHING,
            toggle = {
                when (dictation.phase) {
                    Dictation.Phase.IDLE -> {
                        heard = ""
                        pasteHeard = true
                        problem = null
                        startDictation()
                    }
                    Dictation.Phase.LISTENING -> dictation.finish()
                    Dictation.Phase.FINISHING -> Unit
                }
            },
        )

        val photoPicker = rememberLauncherForActivityResult(ActivityResultContracts.PickVisualMedia()) { uri ->
            if (uri != null) {
                scope.launch {
                    uploading = "picture"
                    val bytes = runCatching { context.contentResolver.openInputStream(uri)?.use { it.readBytes() } }.getOrNull()
                    if (bytes != null) fleet.uploadTermFile(key, bytes) else problem = "That picture could not be read."
                    uploading = null
                }
            }
        }
        val filePicker = rememberLauncherForActivityResult(ActivityResultContracts.OpenDocument()) { uri ->
            if (uri != null) {
                scope.launch {
                    val name = uri.lastPathSegment?.substringAfterLast('/') ?: "upload.bin"
                    uploading = name
                    val bytes = runCatching { context.contentResolver.openInputStream(uri)?.use { it.readBytes() } }.getOrNull()
                    if (bytes != null) fleet.uploadTermFile(key, bytes, fileName = name) else problem = "That file could not be read."
                    uploading = null
                }
            }
        }

        Column(
            modifier = Modifier
                .fillMaxSize()
                .background(TermColors.background)
                .imePadding(),
        ) {
            TerminalTopBar(
                fleet = fleet,
                key = key,
                title = termItem?.terminal?.label ?: title,
                terminal = termItem?.terminal,
                showBack = showBack,
                uploading = uploading != null,
                onBack = onBack,
                onPaste = ::paste,
                onWrite = { text, done -> typing.paste(text, done) },
                onPhoto = { photoPicker.launch(PickVisualMediaRequest(ActivityResultContracts.PickVisualMedia.ImageOnly)) },
                onFile = { filePicker.launch(arrayOf("*/*")) },
                onOpenConvertedChat = onOpenConvertedChat,
                onProblem = { problem = it },
            )

            val panes = termItem?.terminal?.panes.orEmpty()
            if (panes.size > 1) {
                LazyRow(
                    contentPadding = PaddingValues(horizontal = 10.dp, vertical = 4.dp),
                    horizontalArrangement = Arrangement.spacedBy(6.dp),
                ) {
                    items(panes, key = { it.pane }) { p ->
                        FilterChip(
                            selected = p.pane == key.pane,
                            onClick = { if (p.pane != key.pane) onSwitchPane(PaneKey(key.device, p.pane), p.label ?: p.pane) },
                            label = { Text(p.label ?: "Pane ${panes.indexOf(p) + 1}") },
                        )
                    }
                }
            }

            Box(
                modifier = Modifier
                    .weight(1f)
                    .fillMaxWidth()
                    .onSizeChanged { room = it.width to it.height },
            ) {
                val screen = termState.screen
                if (screen == null) {
                    TermWaiting(
                        problem = termState.problem,
                        link = { fleet.termLink(key.device) },
                        askedAtMs = termState.askedAtMs,
                        onRetry = { fleet.retryTerm(key) },
                    )
                } else {
                    TermView(
                        screen = screen,
                        viewport = viewport,
                        accent = MaterialTheme.colorScheme.primary,
                        actions = TermViewActions(
                            scroll = { fleet.scrollTerm(key, it) },
                            tap = ::toggleKeyboard,
                            copy = ::copy,
                            paste = ::paste,
                        ),
                        modifier = Modifier.fillMaxSize(),
                    )
                }
                // Over the terminal's last lines, not above the keys, so showing
                // them never changes the room the terminal is sized to.
                Column(Modifier.align(Alignment.BottomCenter).fillMaxWidth()) {
                    uploading?.let { TermNotice("Uploading $it…", warning = false) }
                    (problem ?: typing.problem)?.let { TermNotice(it, warning = true) }
                    TermHeldInput(typing)
                    when {
                        dictation.active -> TypedLine(heard, label = "Dictating")
                        typing.echo.isNotEmpty() -> TypedLine(typing.echo, label = if (typing.waiting) "Typed, waiting to be sent" else "Typed, not on the screen yet")
                    }
                }
                // The view that owns the keyboard and hardware keys.
                AndroidView(
                    factory = { ctx ->
                        TermInputView(ctx).also { view ->
                            inputView = view
                            view.post { view.requestFocus() }
                        }
                    },
                    update = { view ->
                        view.typing = typing
                        view.onPaste = ::paste
                        view.onPage = { up ->
                            val page = (termState.size?.rows ?: termState.screen?.rows?.size ?: 24).coerceAtLeast(1)
                            fleet.scrollTerm(key, if (up) page else -page)
                        }
                    },
                    modifier = Modifier.size(1.dp),
                )
            }

            TermKeyRows(
                typing = typing,
                layout = settings.termKeys,
                keyboardShown = keyboardShown,
                dictation = dictationState,
                haptics = settings.haptics,
                onKeyboard = ::toggleKeyboard,
            )
        }
    }
}
