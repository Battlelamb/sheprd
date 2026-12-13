package org.sheprd.remote.ui.design

import android.content.ContentResolver
import android.database.ContentObserver
import android.net.Uri
import android.os.Handler
import android.os.Looper
import android.provider.Settings
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.rounded.CheckCircle
import androidx.compose.material.icons.rounded.Error
import androidx.compose.material.icons.rounded.Pending
import androidx.compose.material.icons.rounded.RadioButtonChecked
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableFloatStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.runtime.withFrameNanos
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.draw.drawBehind
import androidx.compose.ui.draw.drawWithCache
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.StrokeCap
import androidx.compose.ui.graphics.drawscope.DrawScope
import androidx.compose.ui.graphics.drawscope.Stroke
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.tooling.preview.Preview
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import org.sheprd.model.Home
import org.sheprd.model.RowText
import org.sheprd.remote.ui.theme.SheprdTheme
import kotlin.math.roundToInt

private const val DALTONIZER_ENABLED = "accessibility_display_daltonizer_enabled"

/**
 * Observes Android's system Color Correction accessibility setting so status
 * marks can swap to distinct shapes when color alone should not be relied on.
 */
@Composable
fun rememberDifferentiateWithoutColor(): Boolean =
    rememberSystemSetting(Settings.Secure.getUriFor(DALTONIZER_ENABLED)) { resolver ->
        Settings.Secure.getInt(resolver, DALTONIZER_ENABLED, 0) == 1
    }

/**
 * Whether the system's Remove animations setting is on (animator duration
 * scale 0), Android's counterpart to iOS Reduce Motion. Follows the setting
 * while the app runs, so orbits stop or resume without a restart.
 */
@Composable
fun rememberReduceMotion(): Boolean =
    rememberSystemSetting(Settings.Global.getUriFor(Settings.Global.ANIMATOR_DURATION_SCALE)) { resolver ->
        Settings.Global.getFloat(resolver, Settings.Global.ANIMATOR_DURATION_SCALE, 1f) == 0f
    }

/**
 * A system setting read through [read], read again whenever [uri] changes;
 * false when it cannot be read.
 */
@Composable
private fun rememberSystemSetting(uri: Uri, read: (ContentResolver) -> Boolean): Boolean {
    val resolver = LocalContext.current.contentResolver
    fun current(): Boolean = runCatching { read(resolver) }.getOrDefault(false)

    var value by remember(resolver, uri) { mutableStateOf(current()) }
    DisposableEffect(resolver, uri) {
        val observer = object : ContentObserver(Handler(Looper.getMainLooper())) {
            override fun onChange(selfChange: Boolean) {
                value = current()
            }
        }
        runCatching { resolver.registerContentObserver(uri, false, observer) }
        // The setting may have changed between the first read and registering.
        value = current()
        onDispose {
            runCatching { resolver.unregisterContentObserver(observer) }
        }
    }
    return value
}

/**
 * Sheprd's working orbit: a faint ring with a quarter arc turning once every
 * `Tokens.Motion.orbitPeriodMillis`, on a shared wall-clock phase so every
 * orbit turns in step, as on the desktop and iOS. Draws the arc once and
 * rotates it on a GPU layer at about 30 fps; held still when animations are
 * removed.
 */
@Composable
fun WorkingOrbit(
    modifier: Modifier = Modifier,
    color: Color = Tokens.Status.working.current,
    size: Dp = Tokens.Icon.xs,
) {
    val period = Tokens.Motion.orbitPeriodMillis.toLong()
    val degreesPerMs = 360f / period
    val angleState = remember { mutableFloatStateOf((System.currentTimeMillis() % period) * degreesPerMs) }
    val still = rememberReduceMotion()
    LaunchedEffect(period, still) {
        if (still) {
            angleState.floatValue = 0f
            return@LaunchedEffect
        }
        var lastUpdateNanos = 0L
        while (true) {
            withFrameNanos { frameNanos ->
                // Step at ~30 fps so small spinners don't wake RenderThread at 60-120 Hz.
                if (frameNanos - lastUpdateNanos >= 33_000_000L) {
                    lastUpdateNanos = frameNanos
                    angleState.floatValue = ((frameNanos / 1_000_000L) % period) * degreesPerMs
                }
            }
        }
    }
    Box(
        modifier = modifier
            .size(size)
            .semantics { contentDescription = Home.AgentStatus.WORKING.label }
            .graphicsLayer { rotationZ = angleState.floatValue }
            .drawWithCache {
                val stroke = Stroke(width = Tokens.Size.orbitStroke.toPx(), cap = StrokeCap.Round)
                val track = color.copy(alpha = Tokens.Opacity.orbitTrack)
                onDrawBehind {
                    drawCircle(color = track, style = stroke)
                    drawArc(color = color, startAngle = -90f, sweepAngle = 90f, useCenter = false, style = stroke)
                }
            },
    )
}

/**
 * A slim leading status rail on an agent row: red when it needs you, amber
 * while working, teal when done, and hidden while idle or unknown. Dashed
 * when the turn is over and only work it left behind still runs. Draws a
 * distinct glyph instead of a bare capsule when Color Correction is on.
 */
@Composable
fun StatusRail(
    status: Home.AgentStatus,
    modifier: Modifier = Modifier,
    asking: Boolean = false,
    dashed: Boolean = false,
    differentiateWithoutColor: Boolean = rememberDifferentiateWithoutColor(),
) {
    val shown = RowText.railStatus(status, asking) ?: return
    val color = shown.token().current
    val label = if (dashed) "Still running" else shown.label
    if (differentiateWithoutColor) {
        val icon = when (shown) {
            Home.AgentStatus.BLOCKED -> Icons.Rounded.Error
            Home.AgentStatus.WORKING -> if (dashed) Icons.Rounded.RadioButtonChecked else Icons.Rounded.Pending
            Home.AgentStatus.DONE -> Icons.Rounded.CheckCircle
            Home.AgentStatus.IDLE, Home.AgentStatus.UNKNOWN -> return
        }
        Icon(imageVector = icon, contentDescription = label, tint = color, modifier = modifier.size(Tokens.Icon.xs))
    } else {
        Box(
            modifier = modifier
                .width(Tokens.Size.statusRail)
                .clip(RoundedCornerShape(50))
                .then(if (dashed) Modifier.drawBehind { drawDashes(color) } else Modifier.background(color))
                .semantics { contentDescription = label },
        )
    }
}

/** Dashes down the whole height, stretched a little so the last one ends at the bottom edge. */
private fun DrawScope.drawDashes(color: Color) {
    val dash = Tokens.Space.s.toPx()
    val gap = Tokens.Space.xs.toPx()
    val gaps = ((size.height - dash) / (dash + gap)).roundToInt().coerceAtLeast(1)
    val scale = size.height / (gaps * (dash + gap) + dash)
    repeat(gaps + 1) { i ->
        drawRect(color, topLeft = Offset(0f, i * (dash + gap) * scale), size = Size(size.width, dash * scale))
    }
}

/**
 * A workspace's status at a glance: a red dot when it needs you, an orbit while
 * working, a teal dot when done, a green ring when idle, a muted ring otherwise.
 */
@Composable
fun WorkspaceMark(workspace: Home.Workspace, modifier: Modifier = Modifier) {
    val side = Tokens.Size.workspaceMark
    val status = if (workspace.asking) Home.AgentStatus.BLOCKED else workspace.status ?: Home.AgentStatus.UNKNOWN
    when (status) {
        Home.AgentStatus.BLOCKED, Home.AgentStatus.DONE ->
            Box(modifier.size(side).clip(CircleShape).background(status.token().current).semantics { contentDescription = status.label })
        Home.AgentStatus.WORKING -> WorkingOrbit(modifier, size = side + 1.dp)
        Home.AgentStatus.IDLE ->
            Box(modifier.size(side).border(1.5.dp, Tokens.Status.idle.current, CircleShape).semantics { contentDescription = status.label })
        Home.AgentStatus.UNKNOWN ->
            Box(modifier.size(side).border(1.5.dp, MaterialTheme.colorScheme.outlineVariant, CircleShape))
    }
}

/** The unread dot shown in place of an agent row’s disclosure chevron. */
@Composable
fun InlineUnreadDot(modifier: Modifier = Modifier) {
    Box(
        modifier = modifier
            .size(Tokens.Size.unreadDot)
            .clip(CircleShape)
            .background(MaterialTheme.colorScheme.primary)
            .semantics { contentDescription = "Unread" },
    )
}

@Preview(name = "Status marks")
@Composable
private fun StatusMarksPreview() {
    SheprdTheme {
        Row(Modifier.padding(Tokens.Space.xl), horizontalArrangement = Arrangement.spacedBy(Tokens.Space.l), verticalAlignment = Alignment.CenterVertically) {
            WorkingOrbit()
            WorkingOrbit(size = 18.dp)
            Home.AgentStatus.entries.forEach { StatusRail(it, Modifier.height(32.dp), differentiateWithoutColor = false) }
            Home.AgentStatus.entries.forEach { StatusRail(it, differentiateWithoutColor = true) }
            StatusRail(Home.AgentStatus.WORKING, Modifier.height(32.dp), dashed = true, differentiateWithoutColor = false)
            InlineUnreadDot()
        }
    }
}
