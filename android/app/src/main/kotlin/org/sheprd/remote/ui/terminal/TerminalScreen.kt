package org.sheprd.remote.ui.terminal

import android.content.ClipData
import android.content.ClipboardManager
import android.os.SystemClock
import android.view.HapticFeedbackConstants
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
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.lazy.LazyRow
import androidx.compose.foundation.lazy.items
import androidx.compose.material3.FilterChip
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.key as keyed
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clipToBounds
import androidx.compose.ui.layout.onGloballyPositioned
import androidx.compose.ui.layout.onSizeChanged
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.platform.LocalView
import androidx.compose.ui.unit.IntSize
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
import org.sheprd.model.TermScreen
import org.sheprd.model.TerminalItem
import org.sheprd.remote.data.FleetUiState
import org.sheprd.remote.data.UserSettings
import org.sheprd.remote.ui.design.TermSizePill
import org.sheprd.remote.ui.design.Tokens
import org.sheprd.remote.ui.theme.SheprdColors
import org.sheprd.remote.ui.theme.SheprdTheme
import org.sheprd.terminal.TermDictation
import org.sheprd.terminal.TermGeometry
import org.sheprd.terminal.TermHeld
import org.sheprd.terminal.TermStops
import org.sheprd.terminal.TermThemes

/**
 * Terminal A (iOS `TerminalScreen`): the pane's screen full bleed as a cell
 * grid in the person's theme, font, and text size, which a pinch changes,
 * sized to this phone. A sideways swipe goes to the next pane or tab. The two
 * key rows are docked above the keyboard; paste, long text, pictures, and
 * files are in the header, the tab's other panes in chips, and then the
 * Sheprd actions. What surrounds the terminal is always dark.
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
    /** Shows a pane a swipe went to in this one's place; [key] then changes with the screen still up. */
    onSwipePane: (PaneKey, String) -> Unit,
    onOpenConvertedChat: (PaneKey, String) -> Unit,
) {
    val settings by fleet.settings.collectAsState()
    SheprdTheme(appearance = AppAppearance.DARK, appFont = settings.appFont, textSize = settings.textSize) {
        // Read anew for each key: what is collected starts from its own pane, never from the one before.
        val termItem by keyed(key) {
            remember { fleet.state.map { it.terminalItem(key) }.distinctUntilChanged() }
                .collectAsState(initial = remember { fleet.state.value.terminalItem(key) })
        }
        val termFlow = remember(key) { fleet.observeTerm(key) }
        val termState by keyed(key) { termFlow.collectAsState() }
        val scope = rememberCoroutineScope()
        val context = LocalContext.current
        val density = LocalDensity.current.density
        val typing = remember(key) { TermTyping.forPane(key) { TermTyping(send = { input, current -> fleet.sendTerm(key, input, current) }) } }
        val font = remember(settings.termFont) { TermFont.of(context, settings.termFont) }
        val colors = remember(settings.termTheme) { TermColors(TermThemes.named(settings.termTheme)) }
        var room by remember { mutableStateOf(IntSize.Zero) }
        // Drawn from the first frame, so a pane slid in stays as it was shown.
        fun viewportOf(screen: TermScreen?) = TermViewport(font, colors, settings.termPoints, density).also {
            it.room(room.width, room.height)
            if (screen != null) it.show(screen)
        }
        val viewport = remember(key) { viewportOf(termFlow.value.screen) }
        var inputView by remember { mutableStateOf<TermInputView?>(null) }
        var problem by remember(key) { mutableStateOf<String?>(null) }
        var uploading by remember(key) { mutableStateOf<String?>(null) }
        val keyboardShown = WindowInsets.isImeVisible

        DisposableEffect(key) {
            onDispose { fleet.closeTerm(key) }
        }
        TermTypingLink(fleet, key, termFlow, typing, locks = settings.requireBiometricLock)
        LaunchedEffect(viewport, font, colors, settings.termPoints) { viewport.style(font, colors, settings.termPoints) }
        LaunchedEffect(viewport, termState.size) {
            viewport.asked(termState.size)
            delay(TermHeld.SETTLE_MS)
            viewport.settled()
        }

        // The room the screen has and the text's size set the terminal's; they
        // settle first, so a keyboard sliding in resizes once. A pane swiped
        // to finds them settled already.
        val fitTo = Triple(room, font, viewport.points)
        var settled by remember { mutableStateOf<Any?>(null) }
        LaunchedEffect(key, fitTo) {
            if (settled != fitTo) delay(TermGeometry.SETTLE_MS)
            settled = fitTo
            viewport.wanted?.let { fleet.sizeTerm(key, it) }
        }

        val pill = remember(viewport) { mutableStateOf<Int?>(null) }
        var pinching by remember(viewport) { mutableStateOf(false) }
        LaunchedEffect(viewport, pinching, pill.value) {
            if (pinching || pill.value == null) return@LaunchedEffect
            delay(PILL_MS)
            pill.value = null
        }
        val view = LocalView.current
        fun sizing(points: Int) {
            // The first word of a pinch is the size it starts from.
            if (pinching && settings.haptics) view.performHapticFeedback(HapticFeedbackConstants.CLOCK_TICK)
            pinching = true
            pill.value = points
        }

        fun sized(points: Int) {
            pinching = false
            pill.value = points
            viewport.resize(points)
            scope.launch { fleet.repository.updateSettings { it.copy(termPoints = points) } }
        }

        val pager = rememberTermPager(
            key = key,
            neighbor = { step -> termItem?.let { TermStops.next(it.workspace.terminals, key.pane, step) } },
            holdsInput = { typing.waiting },
            go = { onSwipePane(PaneKey(key.device, it.pane), it.title) },
        )

        fun paste() {
            val clip = context.getSystemService(ClipboardManager::class.java)?.primaryClip
            val text = clip?.takeIf { it.itemCount > 0 }?.getItemAt(0)?.coerceToText(context)?.toString()
            if (!text.isNullOrEmpty()) typing.paste(text)
        }

        fun copy(text: String) {
            context.getSystemService(ClipboardManager::class.java)?.setPrimaryClip(ClipData.newPlainText("Terminal", text))
        }

        fun showKeyboard(shown: Boolean) {
            val view = inputView ?: return
            if (shown) view.showKeyboard() else view.hideKeyboard()
        }

        fun toggleKeyboard() = showKeyboard(!keyboardShown)

        // Dictation pastes what was heard once it stops, leaving Return to the
        // person so a misheard command never runs. Leaving cancels the paste.
        var heard by remember(key) { mutableStateOf("") }
        var pasteHeard by remember(key) { mutableStateOf(false) }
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
                .background(SheprdColors.TerminalBackground)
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
                // Its bar stays dark over any theme, as the others do.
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
                    .clipToBounds()
                    .background(colors.background)
                    .onGloballyPositioned { pager.coordinates = it }
                    .onSizeChanged {
                        room = it
                        viewport.room(it.width, it.height)
                    },
            ) {
                val screen = termState.screen
                if (screen == null) {
                    Box(Modifier.fillMaxSize().swipesPanes(pager)) {
                        OverTerminal(colors, settings) {
                            TermWaiting(
                                problem = termState.problem,
                                link = { fleet.termLink(key.device) },
                                askedAtMs = termState.askedAtMs,
                                onRetry = { fleet.retryTerm(key) },
                            )
                        }
                    }
                } else {
                    TermView(
                        screen = screen,
                        viewport = viewport,
                        pager = pager,
                        accent = colors.mark(MaterialTheme.colorScheme.primary, screen),
                        actions = TermViewActions(
                            scroll = { fleet.scrollTerm(key, it) },
                            tap = {
                                val shown = keyboardShown
                                showKeyboard(!shown)
                                val undo = { showKeyboard(shown) }
                                undo
                            },
                            sizing = ::sizing,
                            sized = ::sized,
                            copy = ::copy,
                            paste = ::paste,
                        ),
                        modifier = Modifier.fillMaxSize(),
                    )
                }
                val beside = pager.beside
                val neighbor = if (beside == 0) null else TermStops.next(termItem?.workspace?.terminals.orEmpty(), key.pane, beside)
                if (neighbor != null) {
                    val preview = remember(neighbor.pane) { viewportOf(fleet.lastTermScreen(PaneKey(key.device, neighbor.pane))) }
                    TermNeighbor(pager, beside, preview) {
                        val asked = remember { SystemClock.elapsedRealtime() }
                        OverTerminal(colors, settings) {
                            TermWaiting(problem = null, link = { fleet.termLink(key.device) }, askedAtMs = asked, onRetry = {})
                        }
                    }
                }
                pill.value?.let { points ->
                    viewport.sizeAt(points)?.let {
                        TermSizePill(it.cols, it.rows, points, Modifier.align(Alignment.TopCenter).padding(top = Tokens.Space.m))
                    }
                }
                // Over the terminal's last lines, not above the keys, so showing
                // them never changes the room the terminal is sized to.
                Column(Modifier.align(Alignment.BottomCenter).fillMaxWidth(), horizontalAlignment = Alignment.CenterHorizontally) {
                    TermPagerDots(
                        pager = pager,
                        count = panes.size,
                        current = panes.indexOfFirst { it.pane == key.pane },
                        ink = colors.mark(colors.foreground, screen),
                    )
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
                        view.attach(typing)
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

/** How long the size stays shown after a pinch. */
private const val PILL_MS = 1_200L

/** What is written on the terminal itself, not on a bar: in the colors that read on its theme. */
@Composable
private fun OverTerminal(colors: TermColors, settings: UserSettings, content: @Composable () -> Unit) = SheprdTheme(
    appearance = if (colors.theme.light) AppAppearance.LIGHT else AppAppearance.DARK,
    appFont = settings.appFont,
    textSize = settings.textSize,
    content = content,
)

private fun FleetUiState.terminalItem(key: PaneKey): TerminalItem? = terminalItems.firstOrNull { item ->
    item.computer.device == key.device && item.terminal.panes.any { it.pane == key.pane }
}
