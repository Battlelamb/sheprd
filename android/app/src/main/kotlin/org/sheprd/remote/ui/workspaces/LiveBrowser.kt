package org.sheprd.remote.ui.workspaces

import android.util.Base64
import androidx.compose.foundation.Image
import androidx.compose.foundation.gestures.awaitEachGesture
import androidx.compose.foundation.gestures.awaitFirstDown
import androidx.compose.foundation.gestures.calculatePan
import androidx.compose.foundation.gestures.calculateZoom
import androidx.compose.foundation.layout.*
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.filled.ArrowBack
import androidx.compose.material.icons.automirrored.filled.ArrowForward
import androidx.compose.material.icons.filled.Add
import androidx.compose.material.icons.filled.Keyboard
import androidx.compose.material.icons.filled.Refresh
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clipToBounds
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.graphics.ImageBitmap
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.window.Dialog
import androidx.compose.ui.window.DialogProperties
import androidx.compose.ui.window.SecureFlagPolicy
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.LifecycleEventObserver
import androidx.lifecycle.compose.LocalLifecycleOwner
import java.util.UUID
import kotlinx.coroutines.*
import org.sheprd.model.BrowserAction
import org.sheprd.model.BrowserInput
import org.sheprd.model.BrowserRequest
import org.sheprd.model.Home
import org.sheprd.model.WorkspaceKey
import org.sheprd.remote.data.FleetController
import org.sheprd.remote.ui.chat.safeDecodeMachineBitmap
import org.sheprd.remote.ui.design.ButtonRole
import org.sheprd.remote.ui.design.SheprdButton
import org.sheprd.remote.ui.design.Tokens

@Composable
internal fun BrowserControlBar(control: Boolean, busy: Boolean, device: Boolean = false, act: () -> Unit) {
    Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically) {
        Text(if (!control) "Watching" else if (device) "You have control" else "You control this tab", Modifier.weight(1f),
            style = MaterialTheme.typography.titleMedium)
        SheprdButton(if (control) "Hand back" else "Take control", act,
            role = if (control) ButtonRole.SECONDARY else ButtonRole.PROMINENT, enabled = !busy)
    }
}

@Composable
internal fun LiveBrowserDialog(
    fleet: FleetController, key: WorkspaceKey, tab: Home.Browser?, online: Boolean, close: () -> Unit,
) {
    val owner = LocalLifecycleOwner.current
    var resumed by remember { mutableStateOf(owner.lifecycle.currentState.isAtLeast(Lifecycle.State.RESUMED)) }
    var session by remember { mutableStateOf<String?>(null) }
    var image by remember { mutableStateOf<ImageBitmap?>(null) }
    var frame by remember { mutableLongStateOf(0L) }
    var pending by remember { mutableStateOf<BrowserRequest?>(null) }
    var touching by remember { mutableStateOf(false) }
    var sending by remember { mutableStateOf(false) }
    var control by remember { mutableStateOf(false) }
    var message by remember { mutableStateOf("") }
    var dialog by remember { mutableStateOf<org.sheprd.model.BrowserReply?>(null) }
    var entry by remember { mutableStateOf<String?>(null) }
    var draft by remember { mutableStateOf("") }
    val address = remember(tab?.url) {
        tab?.url?.let { value ->
            val uri = android.net.Uri.parse(value)
            if (uri.userInfo == null) value.substringBefore('?').substringBefore('#') else null
        }.orEmpty()
    }
    val busy = sending || frame == 0L || pending != null
    fun stop(reason: String) {
        session = null
        frame = 0
        control = false
        image = null
        pending = null
        sending = false
        dialog = null
        entry = null
        draft = ""
        message = reason
    }
    fun submit(action: BrowserAction, started: Long = frame) {
        val id = session ?: return
        if (!BrowserInput.accepts(started, frame, sending, pending != null)) {
            message = "The view refreshed. Check it and try again."
            return
        }
        pending = BrowserRequest(id, key.workspace, frame, action)
        message = "Sending…"
    }
    DisposableEffect(owner) {
        val listener = LifecycleEventObserver { _, event ->
            if (event == Lifecycle.Event.ON_RESUME) resumed = true
            if (event == Lifecycle.Event.ON_PAUSE) {
                resumed = false
                stop("Sharing paused. Request a fresh view.")
            }
        }
        owner.lifecycle.addObserver(listener)
        onDispose { owner.lifecycle.removeObserver(listener) }
    }
    LaunchedEffect(key, session, tab?.tab, online, resumed) {
        if (!resumed || !online || tab == null) {
            stop("Tab closed or computer offline. Input was not retried.")
            return@LaunchedEffect
        }
        val id = session ?: return@LaunchedEffect
        var first = true
        var waiting = true
        var repeats = 0
        try {
            while (isActive && session == id) {
                val request = pending ?: BrowserRequest(id, key.workspace, frame, BrowserAction(if (first) "watch" else "frame"))
                sending = true
                pending = null
                first = false
                val answer = fleet.browserAction(key.device, tab.tab, request)
                if (session != id) break
                when (answer.state) {
                    "waiting" -> {
                        waiting = true
                        frame = 0
                        message = "Waiting for approval in this tab on the computer…"
                    }
                    "ready" -> {
                        val jpeg = requireNotNull(answer.jpeg)
                        require(jpeg.length <= 2796204)
                        val decoded = withContext(Dispatchers.Default) {
                            safeDecodeMachineBitmap(Base64.decode(jpeg, Base64.NO_WRAP))
                        }
                        if (session != id) break
                        image = requireNotNull(decoded)
                        repeats = 0
                        if (waiting && pending == null) message = ""
                        waiting = false
                        control = requireNotNull(answer.control)
                        frame = requireNotNull(answer.frame).also { require(it > 0) }
                    }
                    "unchanged" -> {
                        require(image != null && frame != 0L && answer.control == control)
                        frame = requireNotNull(answer.frame).also { require(it > 0) }
                        repeats = (repeats + 1).coerceAtMost(8)
                    }
                    "dialog" -> {
                        val stamp = requireNotNull(answer.frame)
                        if (dialog?.frame != stamp || entry == null && pending == null) {
                            dialog = answer
                            entry = "dialog"
                            draft = ""
                        }
                        frame = stamp
                        message = "Page waiting for your answer"
                    }
                    "created" -> { frame = 0; message = "Background tab added to this workspace." }
                    "applied" -> {
                        dialog = null
                        if (request.action.kind == "release") control = false
                        frame = 0
                        message = ""
                    }
                    "stale" -> { message = "The page changed. Check it before trying again."; frame = 0 }
                    "private" -> stop("Private page. Continue on the computer.")
                    "busy" -> stop("Another device is using this browser.")
                    "unavailable" -> stop("Page or action unavailable. Check the tab on the computer.")
                    else -> stop("Sharing ended. Request a fresh view.")
                }
                sending = false
                val ticks = when {
                    answer.state == "waiting" || answer.state == "dialog" -> 25
                    frame == 0L -> 4
                    else -> (if (control) 7 else 12) + repeats * 3
                }
                repeat(ticks) { if (pending == null && session == id) delay(20) }
                repeat(40) { if (touching && pending == null && session == id) delay(20) }
            }
        } catch (e: CancellationException) {
            throw e
        } catch (_: Exception) {
            if (session == id) stop("Disconnected. The last action may have arrived. Nothing was retried.")
        } finally {
            withContext(NonCancellable) {
                runCatching {
                    fleet.browserAction(key.device, tab.tab, BrowserRequest(id, key.workspace, 0, BrowserAction("stop")))
                }
            }
        }
    }
    Dialog(onDismissRequest = close, properties = DialogProperties(
        usePlatformDefaultWidth = false, securePolicy = SecureFlagPolicy.SecureOn,
    )) {
        Surface(Modifier.fillMaxSize()) {
            Column(Modifier.safeDrawingPadding().padding(Tokens.Space.xl),
                horizontalAlignment = Alignment.CenterHorizontally, verticalArrangement = Arrangement.spacedBy(Tokens.Space.m)) {
                Row(verticalAlignment = Alignment.CenterVertically) {
                    Text(tab?.title.orEmpty(), Modifier.weight(1f), maxLines = 1, overflow = TextOverflow.Ellipsis,
                        style = MaterialTheme.typography.titleMedium)
                    TextButton(onClick = close) { Text("Done") }
                }
                TextButton(onClick = { draft = address; entry = "navigate" }, enabled = control && !busy) {
                    Text(address, maxLines = 1, overflow = TextOverflow.MiddleEllipsis)
                }
                val bitmap = image
                if (session == null) {
                    Spacer(Modifier.weight(1f))
                    Text("Watch the signed-in desktop tab. Viewing and control each need approval on the computer.")
                    SheprdButton("Request live view", {
                        message = "Waiting for the computer…"
                        session = UUID.randomUUID().toString()
                    }, enabled = online && resumed && tab != null)
                    Spacer(Modifier.weight(1f))
                } else if (bitmap == null) {
                    Spacer(Modifier.weight(1f))
                    CircularProgressIndicator()
                    Spacer(Modifier.weight(1f))
                } else {
                    BrowserViewport(bitmap, Modifier.weight(1f).fillMaxWidth(), control,
                        if (busy) 0L else frame, { touching = it }, ::submit)
                    BrowserControlBar(control, busy) { submit(BrowserAction(if (control) "release" else "claim")) }
                    Row {
                        IconButton({ submit(BrowserAction("back")) }, enabled = control && !busy) {
                            Icon(Icons.AutoMirrored.Filled.ArrowBack, "Page back")
                        }
                        IconButton({ submit(BrowserAction("forward")) }, enabled = control && !busy) {
                            Icon(Icons.AutoMirrored.Filled.ArrowForward, "Page forward")
                        }
                        IconButton({ submit(BrowserAction("reload")) }, enabled = control && !busy) {
                            Icon(Icons.Default.Refresh, "Reload")
                        }
                        IconButton({ entry = "new_tab"; draft = address }, enabled = control && !busy) {
                            Icon(Icons.Default.Add, "New background tab")
                        }
                        IconButton({ entry = "insert"; draft = "" }, enabled = control && !busy) {
                            Icon(Icons.Default.Keyboard, "Type in focused field")
                        }
                    }
                }
                if (message.isNotEmpty()) Text(message, style = MaterialTheme.typography.bodyMedium)
            }
        }
    }
    entry?.let { mode ->
        val pagePrompt = mode == "dialog"
        val needsText = !pagePrompt || dialog?.kind == "prompt"
        val cancel = {
            if (pagePrompt) submit(BrowserAction("dialog", accept = false))
            entry = null
            draft = ""
        }
        AlertDialog(
            properties = DialogProperties(securePolicy = SecureFlagPolicy.SecureOn),
            onDismissRequest = cancel,
            title = { Text(when (mode) {
                "insert" -> "Type in focused field"
                "new_tab" -> "New same-site tab"
                "dialog" -> "Page dialog · ${dialog?.origin.orEmpty()}"
                else -> "Same-site address"
            }) },
            text = {
                Column {
                    if (pagePrompt) Text(dialog?.message.orEmpty())
                    if (needsText) OutlinedTextField(draft, { draft = it }, singleLine = true,
                        supportingText = { Text("Never enter secrets here.") })
                }
            },
            confirmButton = {
                TextButton(enabled = (pagePrompt || draft.isNotEmpty()) && draft.toByteArray().size <= 2048 && !busy, onClick = {
                    submit(when (mode) {
                        "insert" -> BrowserAction(mode, text = draft)
                        "dialog" -> BrowserAction(mode, text = draft, accept = true)
                        else -> BrowserAction(mode, url = draft)
                    })
                    entry = null
                    draft = ""
                }) { Text(when (mode) { "insert" -> "Insert"; "new_tab" -> "Open in background"; "dialog" -> "OK"; else -> "Go" }) }
            },
            dismissButton = { if (!pagePrompt || dialog?.kind != "alert") TextButton(cancel) { Text("Cancel") } },
        )
    }
}

@Composable
private fun BrowserViewport(
    image: ImageBitmap, modifier: Modifier, enabled: Boolean, frame: Long,
    touching: (Boolean) -> Unit, submit: (BrowserAction, Long) -> Unit,
) {
    var zoom by remember { mutableFloatStateOf(1f) }
    var pan by remember { mutableStateOf(Offset.Zero) }
    val send by rememberUpdatedState(submit)
    val currentFrame by rememberUpdatedState(frame)
    Box(modifier.clipToBounds(), contentAlignment = Alignment.Center) {
        Image(image, "Live desktop tab", Modifier.fillMaxSize()
            .pointerInput(image.width, image.height, enabled) {
                awaitEachGesture {
                    val down = awaitFirstDown()
                    val startFrame = currentFrame
                    touching(true)
                    try {
                        val fit = minOf(size.width.toFloat() / image.width, size.height.toFloat() / image.height)
                        if (fit <= 0f) return@awaitEachGesture
                        var pinch = false
                        var moved = false
                        var distance = Offset.Zero
                        do {
                            val event = awaitPointerEvent()
                            if (event.changes.any { it.isConsumed }) return@awaitEachGesture
                            pinch = pinch || event.changes.size > 1
                            val delta = event.calculatePan()
                            distance += delta
                            moved = moved || distance.getDistance() > viewConfiguration.touchSlop
                            if (pinch || moved) {
                                zoom = (zoom * event.calculateZoom()).coerceIn(1f, 3f)
                                val dx = ((image.width * fit * zoom - size.width) / 2f).coerceAtLeast(0f)
                                val dy = ((image.height * fit * zoom - size.height) / 2f).coerceAtLeast(0f)
                                pan = Offset((pan.x + delta.x).coerceIn(-dx, dx), (pan.y + delta.y).coerceIn(-dy, dy))
                                event.changes.forEach { it.consume() }
                            }
                        } while (event.changes.any { it.pressed })
                        // A pinch never becomes a page scroll. One drag sends one
                        // bounded request, only if the displayed image survived.
                        if (pinch || !enabled) return@awaitEachGesture
                        if (moved) {
                            val dy = (-distance.y / fit).toInt().coerceIn(-2000, 2000)
                            if (zoom == 1f && dy != 0) send(BrowserAction("scroll", dy = dy), startFrame)
                        } else {
                            val x = (down.position.x - size.width / 2f - pan.x) / (image.width * fit * zoom) + .5f
                            val y = (down.position.y - size.height / 2f - pan.y) / (image.height * fit * zoom) + .5f
                            if (x >= 0f && y >= 0f && x < 1f && y < 1f)
                                send(BrowserAction("tap", x = (x * 10000).toInt(), y = (y * 10000).toInt()), startFrame)
                        }
                    } finally {
                        touching(false)
                    }
                }
            }
            .graphicsLayer { scaleX = zoom; scaleY = zoom; translationX = pan.x; translationY = pan.y })
        TextButton({ zoom = if (zoom > 1f) 1f else 2f; pan = Offset.Zero }, Modifier.align(Alignment.BottomEnd)) {
            Text(if (zoom > 1f) "Fit" else "Magnify")
        }
    }
}
