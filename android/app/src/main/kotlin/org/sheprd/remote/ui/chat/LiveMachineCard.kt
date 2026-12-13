package org.sheprd.remote.ui.chat

import android.graphics.BitmapFactory
import androidx.compose.foundation.Image
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.gestures.detectTransformGestures
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.Close
import androidx.compose.material.icons.filled.Computer
import androidx.compose.material.icons.filled.Fullscreen
import androidx.compose.material.icons.filled.Pause
import androidx.compose.material.icons.filled.PlayArrow
import androidx.compose.material.icons.filled.Refresh
import androidx.compose.material.icons.filled.Smartphone
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableFloatStateOf
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.ImageBitmap
import androidx.compose.ui.graphics.asImageBitmap
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.window.Dialog
import androidx.compose.ui.window.DialogProperties
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.LifecycleEventObserver
import androidx.lifecycle.compose.LocalLifecycleOwner
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.currentCoroutineContext
import kotlinx.coroutines.delay
import kotlinx.coroutines.ensureActive
import kotlinx.coroutines.isActive
import kotlinx.coroutines.withContext
import org.sheprd.model.Home
import org.sheprd.model.MachineFramePacer
import org.sheprd.model.MachineFrameResult
import org.sheprd.model.MachineStreamMode
import org.sheprd.remote.data.FleetController

/**
 * Adaptive low-bandwidth live VM preview state for one chat screen.
 */
class LiveMachineViewerState {
    val recording = StreamRecording()
    private var targetKey: String? = null
    var bitmap by mutableStateOf<ImageBitmap?>(null)
    var lastHash by mutableStateOf<String?>(null)
    var lastBytes by mutableIntStateOf(0)
    var problem by mutableStateOf<String?>(null)
    var mode by mutableStateOf(MachineStreamMode.LIVE)
    var unchangedStreak by mutableIntStateOf(0)
    var refreshToken by mutableIntStateOf(0)
    val pacer = MachineFramePacer()

    private fun keyFor(device: String, machine: Home.Machine?): String? =
        machine?.let { "$device:${it.displayId ?: it.name}:${it.hostId.orEmpty()}" }

    fun syncTarget(device: String, machine: Home.Machine?) {
        val nextKey = keyFor(device, machine)
        if (targetKey == nextKey) return
        recording.reset()
        targetKey = nextKey
        bitmap = null
        lastHash = null
        lastBytes = 0
        problem = null
        pacer.setMode(pacer.mode)
        unchangedStreak = 0
    }

    fun matchesTarget(device: String, machine: Home.Machine): Boolean =
        targetKey == keyFor(device, machine)

    fun toggleSpeed() {
        pacer.toggleSpeed()
        mode = pacer.mode
        unchangedStreak = pacer.unchangedStreak
    }

    fun togglePause() {
        recording.stop()
        pacer.togglePause()
        mode = pacer.mode
        unchangedStreak = pacer.unchangedStreak
    }

    fun requestSnapshot() {
        refreshToken += 1
    }

    fun speedChipLabel(): String =
        if (mode == MachineStreamMode.PAUSED) pacer.resumeMode.label else mode.label

    fun statusLabel(machine: Home.Machine): String = when {
        mode == MachineStreamMode.PAUSED -> "Paused"
        !machine.isRunning -> machine.state.replaceFirstChar { it.uppercase() }
        mode == MachineStreamMode.SLOW ->
            if (lastBytes > 0) "Eco · ${(lastBytes + 1023) / 1024} KB" else "Eco"
        mode == MachineStreamMode.ON_ACTION ->
            if (lastBytes > 0) "On action · ${(lastBytes + 1023) / 1024} KB" else "On action"
        unchangedStreak >= 2 -> "Live · idle"
        lastBytes > 0 -> "Live · ${(lastBytes + 1023) / 1024} KB"
        else -> "Live"
    }
}

@Composable
fun LiveMachineToolbarAction(
    machine: Home.Machine,
    active: Boolean,
    onClick: () -> Unit,
) {
    IconButton(onClick = onClick) {
        Box {
            Icon(
                if (machine.isAndroid) Icons.Default.Smartphone else Icons.Default.Computer,
                contentDescription = if (active) "Hide live display ${machine.name}" else "Show live display ${machine.name}",
                tint = if (active) MaterialTheme.colorScheme.primary else MaterialTheme.colorScheme.onSurfaceVariant,
            )
            Box(
                modifier = Modifier
                    .align(Alignment.TopEnd)
                    .size(7.dp)
                    .clip(CircleShape)
                    .background(if (machine.isRunning) Color(0xFF34C759) else Color(0xFFFF9F0A)),
            )
        }
    }
}

@Composable
fun LiveMachineCard(
    fleet: FleetController,
    device: String,
    machine: Home.Machine,
    state: LiveMachineViewerState,
    expanded: Boolean,
    onExpand: () -> Unit,
    onClose: () -> Unit,
) {
    DisposableEffect(state) { onDispose { state.recording.stop() } }
    LiveMachineLoop(
        fleet = fleet,
        device = device,
        machine = machine,
        state = state,
        expanded = false,
        enabled = !expanded,
    )
    Surface(
        modifier = Modifier
            .fillMaxWidth()
            .padding(horizontal = 12.dp, vertical = 6.dp),
        shape = RoundedCornerShape(12.dp),
        tonalElevation = 2.dp,
    ) {
        Column {
            Row(
                modifier = Modifier
                    .fillMaxWidth()
                    .padding(horizontal = 10.dp, vertical = 4.dp),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(6.dp),
            ) {
                val dotColor = when {
                    state.mode == MachineStreamMode.PAUSED -> MaterialTheme.colorScheme.outline
                    !machine.isRunning -> Color(0xFFFF9F0A)
                    state.unchangedStreak >= 2 -> MaterialTheme.colorScheme.primary
                    else -> Color(0xFF34C759)
                }
                Box(modifier = Modifier.size(7.dp).clip(CircleShape).background(dotColor))
                Text(
                    machine.name,
                    modifier = Modifier.weight(1f),
                    style = MaterialTheme.typography.labelMedium,
                    fontWeight = FontWeight.SemiBold,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                )
                Text(
                    state.statusLabel(machine),
                    style = MaterialTheme.typography.labelSmall,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                    maxLines = 1,
                    modifier = Modifier.weight(1f),
                )
                Surface(
                    shape = RoundedCornerShape(999.dp),
                    color = MaterialTheme.colorScheme.secondaryContainer,
                    modifier = Modifier.clickable { state.toggleSpeed() },
                ) {
                    Text(
                        state.speedChipLabel(),
                        style = MaterialTheme.typography.labelSmall,
                        fontWeight = FontWeight.SemiBold,
                        modifier = Modifier.padding(horizontal = 8.dp, vertical = 3.dp),
                    )
                }
                if (state.mode == MachineStreamMode.ON_ACTION) {
                    IconButton(onClick = { state.requestSnapshot() }, modifier = Modifier.size(28.dp)) {
                        Icon(Icons.Default.Refresh, contentDescription = "Refresh", modifier = Modifier.size(16.dp))
                    }
                }
                RecordingAction(state, machine)
                IconButton(onClick = { state.togglePause() }, modifier = Modifier.size(28.dp)) {
                    Icon(
                        if (state.mode == MachineStreamMode.PAUSED) Icons.Default.PlayArrow else Icons.Default.Pause,
                        contentDescription = if (state.mode == MachineStreamMode.PAUSED) "Resume" else "Pause",
                        modifier = Modifier.size(16.dp),
                    )
                }
                IconButton(onClick = onExpand, modifier = Modifier.size(28.dp)) {
                    Icon(Icons.Default.Fullscreen, contentDescription = "Expand", modifier = Modifier.size(16.dp))
                }
                IconButton(onClick = onClose, modifier = Modifier.size(28.dp)) {
                    Icon(Icons.Default.Close, contentDescription = "Close", modifier = Modifier.size(16.dp))
                }
            }
            HorizontalDivider()
            Box(
                modifier = Modifier
                    .fillMaxWidth()
                    .height(190.dp)
                    .background(Color.Black)
                    .clickable(onClick = onExpand),
                contentAlignment = Alignment.Center,
            ) {
                val frame = state.bitmap
                if (frame != null) {
                    Image(
                        bitmap = frame,
                        contentDescription = "Live screen of ${machine.name}",
                        contentScale = ContentScale.Fit,
                        modifier = Modifier.fillMaxSize(),
                    )
                } else {
                    Column(horizontalAlignment = Alignment.CenterHorizontally) {
                        CircularProgressIndicator(modifier = Modifier.size(24.dp), color = Color.White, strokeWidth = 2.dp)
                        Spacer(Modifier.height(6.dp))
                        Text(
                            state.problem ?: "Connecting to ${machine.name}…",
                            style = MaterialTheme.typography.labelSmall,
                            color = Color.White.copy(alpha = 0.8f),
                        )
                    }
                }
                val action = machine.lastAction
                if (!action.isNullOrEmpty()) {
                    Surface(
                        shape = RoundedCornerShape(999.dp),
                        color = Color.Black.copy(alpha = 0.72f),
                        modifier = Modifier
                            .align(Alignment.BottomStart)
                            .padding(8.dp),
                    ) {
                        Text(
                            action,
                            style = MaterialTheme.typography.labelSmall,
                            color = Color.White,
                            maxLines = 1,
                            overflow = TextOverflow.Ellipsis,
                            modifier = Modifier.padding(horizontal = 8.dp, vertical = 3.dp),
                        )
                    }
                }
            }
        }
    }
}

@Composable
fun LiveMachineFullScreenDialog(
    fleet: FleetController,
    device: String,
    machine: Home.Machine,
    state: LiveMachineViewerState,
    onDismiss: () -> Unit,
) {
    LiveMachineLoop(
        fleet = fleet,
        device = device,
        machine = machine,
        state = state,
        expanded = true,
        enabled = true,
    )
    var scale by remember { mutableFloatStateOf(1f) }
    Dialog(
        onDismissRequest = onDismiss,
        properties = DialogProperties(usePlatformDefaultWidth = false),
    ) {
        Column(modifier = Modifier.fillMaxSize().background(Color.Black)) {
            Row(
                modifier = Modifier
                    .fillMaxWidth()
                    .background(Color(0xFF111111))
                    .padding(horizontal = 12.dp, vertical = 8.dp),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                Text(
                    machine.name,
                    modifier = Modifier.weight(1f),
                    color = Color.White,
                    style = MaterialTheme.typography.titleSmall,
                    fontWeight = FontWeight.SemiBold,
                )
                Spacer(Modifier.width(8.dp))
                Text(
                    state.statusLabel(machine),
                    color = Color.White.copy(alpha = 0.7f),
                    style = MaterialTheme.typography.labelSmall,
                    modifier = Modifier.weight(1f),
                )
                Surface(
                    shape = RoundedCornerShape(999.dp),
                    color = Color.White.copy(alpha = 0.16f),
                    modifier = Modifier.clickable { state.toggleSpeed() },
                ) {
                    Text(
                        state.speedChipLabel(),
                        color = Color.White,
                        style = MaterialTheme.typography.labelSmall,
                        modifier = Modifier.padding(horizontal = 10.dp, vertical = 4.dp),
                    )
                }
                if (state.mode == MachineStreamMode.ON_ACTION) {
                    IconButton(onClick = { state.requestSnapshot() }) {
                        Icon(Icons.Default.Refresh, contentDescription = "Refresh", tint = Color.White)
                    }
                }
                RecordingAction(state, machine)
                IconButton(onClick = { state.togglePause() }) {
                    Icon(
                        if (state.mode == MachineStreamMode.PAUSED) Icons.Default.PlayArrow else Icons.Default.Pause,
                        contentDescription = "Toggle pause",
                        tint = Color.White,
                    )
                }
                IconButton(onClick = onDismiss) {
                    Icon(Icons.Default.Close, contentDescription = "Close", tint = Color.White)
                }
            }
            Box(
                modifier = Modifier
                    .weight(1f)
                    .fillMaxWidth()
                    .pointerInput(Unit) {
                        detectTransformGestures { _, _, zoom, _ ->
                            scale = (scale * zoom).coerceIn(1f, 4f)
                        }
                    },
                contentAlignment = Alignment.Center,
            ) {
                val frame = state.bitmap
                if (frame != null) {
                    Image(
                        bitmap = frame,
                        contentDescription = "Live screen of ${machine.name}",
                        contentScale = ContentScale.Fit,
                        modifier = Modifier
                            .fillMaxSize()
                            .graphicsLayer(scaleX = scale, scaleY = scale),
                    )
                } else {
                    CircularProgressIndicator(color = Color.White)
                }
                val action = machine.lastAction
                if (!action.isNullOrEmpty()) {
                    Surface(
                        shape = RoundedCornerShape(999.dp),
                        color = Color.Black.copy(alpha = 0.75f),
                        modifier = Modifier
                            .align(Alignment.BottomStart)
                            .padding(14.dp),
                    ) {
                        Text(
                            action,
                            style = MaterialTheme.typography.labelMedium,
                            color = Color.White,
                            maxLines = 1,
                            overflow = TextOverflow.Ellipsis,
                            modifier = Modifier.padding(horizontal = 10.dp, vertical = 5.dp),
                        )
                    }
                }
            }
        }
    }
}

@Composable
private fun RecordingAction(state: LiveMachineViewerState, machine: Home.Machine) {
    val context = LocalContext.current
    val clip = state.recording
    TextButton(
        enabled = clip.recording || (clip.ready && !clip.saving && state.problem == null &&
            machine.isRunning && state.mode != MachineStreamMode.PAUSED),
        onClick = { clip.toggle(context) },
    ) {
        Text(
            when {
                clip.recording -> "■ Stop"
                clip.saving -> "Saving…"
                else -> "Record"
            },
            color = if (clip.recording) MaterialTheme.colorScheme.error else androidx.compose.material3.LocalContentColor.current,
            style = MaterialTheme.typography.labelSmall,
        )
    }
}

// Changing speed or expanding replaces the polling effect. Both loaders use
// runCatching, so cancellation can return as a failure to the outgoing viewer.
internal suspend fun loadViewerFrame(load: suspend () -> Result<MachineFrameResult>): Result<MachineFrameResult> {
    val result = load()
    currentCoroutineContext().ensureActive()
    return result
}

@Composable
private fun LiveMachineLoop(
    fleet: FleetController,
    device: String,
    machine: Home.Machine,
    state: LiveMachineViewerState,
    expanded: Boolean,
    enabled: Boolean,
) {
    val lifecycleOwner = LocalLifecycleOwner.current
    var resumed by remember { mutableStateOf(true) }
    DisposableEffect(lifecycleOwner) {
        val observer = LifecycleEventObserver { _, event ->
            if (event == Lifecycle.Event.ON_RESUME) resumed = true
            if (event == Lifecycle.Event.ON_PAUSE) {
                state.recording.stop()
                resumed = false
            }
        }
        lifecycleOwner.lifecycle.addObserver(observer)
        onDispose { lifecycleOwner.lifecycle.removeObserver(observer) }
    }

    LaunchedEffect(machine.isRunning) {
        if (!machine.isRunning) state.recording.stop()
    }
    val actionTrigger = if (state.mode == MachineStreamMode.ON_ACTION) machine.actionSeq else 0L
    val manualTrigger = if (state.mode == MachineStreamMode.ON_ACTION) state.refreshToken else 0

    LaunchedEffect(device, machine.name, machine.hostId, machine.displayId, expanded, enabled, resumed, state.mode, actionTrigger, manualTrigger) {
        state.syncTarget(device, machine)
        if (!enabled || !resumed || state.mode == MachineStreamMode.PAUSED) return@LaunchedEffect
        if (state.mode == MachineStreamMode.ON_ACTION && state.bitmap != null && machine.actionSeq > 0L) {
            delay(220L)
        }
        while (isActive) {
            val params = state.recording.request ?: state.pacer.requestParams(expanded)
            val (width, quality) = params
            val started = System.currentTimeMillis()
            val result = loadViewerFrame {
                if (machine.displayId != null) {
                    fleet.loadDisplayFrame(device, machine.displayId!!, width, quality, state.lastHash)
                } else {
                    fleet.loadMachineFrame(device, machine.name, machine.hostId, width, quality, state.lastHash)
                }
            }
            if (!state.matchesTarget(device, machine)) break
            val rtt = (System.currentTimeMillis() - started).coerceAtLeast(0L)
            val image = result.getOrNull() as? MachineFrameResult.Image
            val decoded = image?.let {
                withContext(Dispatchers.Default) { safeDecodeMachineBitmap(it.jpeg) }
            }
            // Record can pin the previous picture during fetch or decode. Retry
            // without updating the hash so a static screen still gets captured.
            if (!state.matchesTarget(device, machine)) break
            val pinned = state.recording.request
            if (pinned != null && params != pinned) continue
            val delayMs = result.fold(
                onSuccess = { frame ->
                    state.problem = null
                    state.lastHash = frame.hash
                    val changed = when (frame) {
                        is MachineFrameResult.Image -> {
                            state.lastBytes = frame.jpeg.size
                            if (decoded != null) {
                                state.bitmap = decoded
                                state.recording.accept(frame.jpeg, decoded.width, decoded.height, params)
                            } else {
                                state.recording.stop()
                            }
                            true
                        }
                        is MachineFrameResult.Unchanged -> false
                    }
                    val next = state.pacer.record(changed, rtt, expanded)
                    state.unchangedStreak = state.pacer.unchangedStreak
                    next
                },
                onFailure = { err ->
                    state.recording.stop()
                    state.problem = err.message ?: "Unable to reach virtual machine"
                    val next = state.pacer.record(changed = false, rttMs = 1000L, expanded = expanded)
                    state.unchangedStreak = state.pacer.unchangedStreak
                    next.coerceAtLeast(1500L)
                },
            )
            if (!state.mode.pollsPeriodically) break
            delay(delayMs)
        }
    }
}

private const val MAX_DECODED_FRAME_DIM = 4096
private const val MAX_DECODED_FRAME_PIXELS = 4096L * 2560L

/**
 * Checks JPEG header dimensions before allocating bitmap pixels so an oversized
 * decompression-bomb frame cannot OOM the Android app.
 */
internal fun safeDecodeMachineBitmap(jpeg: ByteArray): ImageBitmap? {
    val bounds = BitmapFactory.Options().apply { inJustDecodeBounds = true }
    BitmapFactory.decodeByteArray(jpeg, 0, jpeg.size, bounds)
    val w = bounds.outWidth
    val h = bounds.outHeight
    if (w !in 1..MAX_DECODED_FRAME_DIM || h !in 1..MAX_DECODED_FRAME_DIM) return null
    if (w.toLong() * h.toLong() > MAX_DECODED_FRAME_PIXELS) return null
    return BitmapFactory.decodeByteArray(jpeg, 0, jpeg.size)?.asImageBitmap()
}
