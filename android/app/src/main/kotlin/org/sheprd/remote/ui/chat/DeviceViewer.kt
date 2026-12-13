package org.sheprd.remote.ui.chat

import android.util.Base64
import androidx.compose.foundation.Image
import androidx.compose.foundation.gestures.awaitEachGesture
import androidx.compose.foundation.gestures.awaitFirstDown
import androidx.compose.foundation.gestures.calculatePan
import androidx.compose.foundation.gestures.calculateZoom
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.Close
import androidx.compose.material.icons.rounded.Devices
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
import org.sheprd.model.DeviceAction
import org.sheprd.model.DeviceRequest
import org.sheprd.model.PaneKey
import org.sheprd.model.Simulator
import org.sheprd.model.canType
import org.sheprd.remote.data.FleetController
import org.sheprd.remote.ui.design.SheprdButton
import org.sheprd.remote.ui.design.Tokens
import org.sheprd.remote.ui.workspaces.BrowserControlBar

@Composable
internal fun DeviceCount(count: Int) {
    BadgedBox(badge = { if (count > 1) Badge { Text("$count") } }) {
        Icon(Icons.Rounded.Devices, "$count devices in this chat")
    }
}

@Composable
internal fun DeviceViewer(
    fleet: FleetController, key: PaneKey, devices: List<Simulator>, host: String, online: Boolean, close: () -> Unit,
) {
    var selected by remember { mutableStateOf(devices.singleOrNull()?.id) }
    val target = devices.find { it.id == selected }
    val owner = LocalLifecycleOwner.current
    var resumed by remember { mutableStateOf(owner.lifecycle.currentState.isAtLeast(Lifecycle.State.RESUMED)) }
    var session by remember { mutableStateOf<String?>(null) }
    var image by remember { mutableStateOf<ImageBitmap?>(null) }
    var frame by remember { mutableLongStateOf(0L) }
    var pending by remember { mutableStateOf<DeviceRequest?>(null) }
    var sending by remember { mutableStateOf(false) }
    var control by remember { mutableStateOf(false) }
    var message by remember { mutableStateOf("") }
    var typing by remember { mutableStateOf<Long?>(null) }
    var draft by remember { mutableStateOf("") }
    val busy = sending || frame == 0L || pending != null
    fun stop(reason: String) {
        session = null
        frame = 0
        control = false
        image = null
        pending = null
        sending = false
        typing = null
        draft = ""
        message = reason
    }
    fun submit(action: DeviceAction) {
        val id = session ?: return
        if (!online || !resumed || target?.managed != true || pending != null || sending) return
        if (action.kind != "release" && (busy || (!control && action.kind != "claim"))) return
        pending = DeviceRequest(id, key.pane, frame, action)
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
    LaunchedEffect(key, session, target, online, resumed) {
        val id = session ?: return@LaunchedEffect
        if (!online || !resumed || target == null) {
            stop("Device closed or disconnected. Check before retrying.")
            return@LaunchedEffect
        }
        var first = true
        var repeats = 0
        try {
            while (session == id) {
                val request = pending ?: DeviceRequest(id, key.pane, frame, DeviceAction(if (first) "watch" else "frame"))
                sending = pending != null
                pending = null
                first = false
                val answer = fleet.deviceAction(key.device, target.id, request)
                if (session != id) break
                sending = false
                when (answer.state) {
                    "waiting" -> {
                        frame = 0
                        message = "Waiting for approval on $host…"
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
                        control = requireNotNull(answer.control) && target.managed
                        frame = requireNotNull(answer.frame).also { require(it > 0) }
                        if (pending != null && pending?.frame != frame && pending?.action?.kind != "release") {
                            pending = null
                            message = "Screen changed. Try again."
                        } else if (pending == null) message = ""
                    }
                    "unchanged" -> {
                        require(image != null && frame != 0L && answer.control == control && answer.frame == frame)
                        repeats = (repeats + 1).coerceAtMost(8)
                    }
                    "applied" -> {
                        if (request.action.kind == "release") control = false
                        frame = 0
                        message = "Refreshing…"
                    }
                    "stale" -> { message = "Screen changed. Input skipped."; frame = 0 }
                    "busy" -> stop("Another phone is using this device.")
                    "unavailable" -> stop("Device or input unavailable. Check the device before retrying.")
                    else -> stop("Sharing ended. Request a fresh view.")
                }
                val ticks = when {
                    answer.state == "waiting" -> 25
                    frame == 0L -> 2
                    else -> (if (control) 7 else 12) + repeats * 3
                }
                repeat(ticks) { if (pending == null && session == id) delay(20) }
            }
        } catch (e: CancellationException) {
            throw e
        } catch (_: Exception) {
            if (session == id) stop("Disconnected. The last action may have arrived. Nothing was retried.")
        } finally {
            withContext(NonCancellable) {
                runCatching {
                    fleet.deviceAction(key.device, target.id, DeviceRequest(id, key.pane, 0, DeviceAction("stop")))
                }
            }
        }
    }
    val secure = SecureFlagPolicy.SecureOn
    Dialog(onDismissRequest = close, properties = DialogProperties(usePlatformDefaultWidth = false, securePolicy = secure)) {
        Surface(Modifier.fillMaxSize()) {
            Column(Modifier.safeDrawingPadding().padding(Tokens.Space.xl), verticalArrangement = Arrangement.spacedBy(Tokens.Space.m)) {
                Row(verticalAlignment = Alignment.CenterVertically) {
                    IconButton(close) { Icon(Icons.Default.Close, "Done") }
                    Text(if (session == null) "Devices in this chat" else target?.label.orEmpty(),
                        style = MaterialTheme.typography.titleLarge, maxLines = 1, overflow = TextOverflow.Ellipsis)
                }
                if (session == null) {
                    Column(Modifier.weight(1f).verticalScroll(rememberScrollState())) {
                        Text(host, style = MaterialTheme.typography.titleMedium)
                        if (devices.isEmpty()) Text("No devices are attached to this chat.")
                        devices.forEach { row ->
                            OutlinedCard(onClick = { selected = row.id }, Modifier.fillMaxWidth().padding(vertical = Tokens.Space.xs)) {
                                ListItem(headlineContent = { Text(row.label) },
                                    supportingContent = { Text(row.platform + if (row.managed) "" else " · Watch only") },
                                    trailingContent = { RadioButton(target == row, null) })
                            }
                        }
                        Text("The whole virtual screen will be visible. Viewing and control each need approval on the computer.")
                    }
                    if (!online) Text("Computer offline")
                    SheprdButton("Request live view", {
                        message = "Requesting view…"
                        session = UUID.randomUUID().toString()
                    }, enabled = target != null && online && resumed)
                } else if (target != null && online && resumed) {
                    Text("${target.platform} · $host")
                    val bitmap = image
                    if (bitmap == null) {
                        Box(Modifier.weight(1f).fillMaxWidth(), contentAlignment = Alignment.Center) { CircularProgressIndicator() }
                    } else {
                        DeviceViewport(bitmap, Modifier.weight(1f).fillMaxWidth(), control && !busy, ::submit)
                        if (target.managed) {
                            BrowserControlBar(control, sending || pending != null || !control && busy, device = true) {
                                submit(DeviceAction(if (control) "release" else "claim"))
                            }
                            Text(if (control) "Agent input paused. Swipe at fit size." else "The agent can still interact with this device.",
                                style = MaterialTheme.typography.bodySmall)
                        } else Text("Watching · View only")
                        if (control) {
                            Row {
                                TextButton({ typing = frame }, enabled = !busy) { Text("Type") }
                                TextButton({ submit(DeviceAction("rotate")) }, enabled = !busy) { Text("Rotate") }
                            }
                        }
                    }
                }
                if (message.isNotEmpty()) Text(message)
            }
        }
    }
    if (typing != null && control && target != null) {
        fun cancel() { typing = null; draft = "" }
        AlertDialog(onDismissRequest = ::cancel, properties = DialogProperties(securePolicy = secure),
            title = { Text("Type in the selected field") },
            text = {
                Column {
                    Text("Avoid secrets. Text goes to the virtual device.")
                    OutlinedTextField(draft, { draft = it }, singleLine = true)
                    if (typing != frame) Text("Screen changed. Select the field again.")
                    else if (draft.isNotEmpty() && !target.canType(draft)) Text("Short text only. Android accepts letters A–Z, digits, spaces and ._-@")
                }
            },
            confirmButton = { TextButton({ submit(DeviceAction("insert", text = draft)); cancel() },
                enabled = !busy && typing == frame && target.canType(draft)) { Text("Insert") } },
            dismissButton = { TextButton(::cancel) { Text("Cancel") } })
    }
}

@Composable
private fun DeviceViewport(image: ImageBitmap, modifier: Modifier, enabled: Boolean, submit: (DeviceAction) -> Unit) {
    var zoom by remember(image.width, image.height) { mutableFloatStateOf(1f) }
    var pan by remember(image.width, image.height) { mutableStateOf(Offset.Zero) }
    val send by rememberUpdatedState(submit)
    val current by rememberUpdatedState(image)
    Box(modifier.clipToBounds(), contentAlignment = Alignment.Center) {
        Image(image, "Virtual device screen", Modifier.fillMaxSize()
            .pointerInput(image.width, image.height, enabled) {
                awaitEachGesture {
                    val down = awaitFirstDown()
                    val start = current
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
                    if (pinch || !enabled || current !== start || moved && zoom > 1f) return@awaitEachGesture
                    val x = (down.position.x - size.width / 2f - pan.x) / (image.width * fit * zoom) + .5f
                    val y = (down.position.y - size.height / 2f - pan.y) / (image.height * fit * zoom) + .5f
                    DeviceAction.gesture(x, y, x + distance.x / (image.width * fit),
                        y + distance.y / (image.height * fit), moved)?.let(send)
                }
            }
            .graphicsLayer { scaleX = zoom; scaleY = zoom; translationX = pan.x; translationY = pan.y })
        TextButton({ zoom = if (zoom > 1f) 1f else 2f; pan = Offset.Zero }, Modifier.align(Alignment.BottomEnd)) {
            Text(if (zoom > 1f) "Fit" else "Zoom")
        }
    }
}
