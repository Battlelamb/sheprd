package org.sheprd.remote.ui.chat

import android.text.format.DateFormat
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.relocation.BringIntoViewRequester
import androidx.compose.foundation.relocation.bringIntoViewRequester
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.rounded.KeyboardArrowRight
import androidx.compose.material.icons.automirrored.rounded.ListAlt
import androidx.compose.material.icons.rounded.*
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalConfiguration
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.semantics.stateDescription
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import java.text.SimpleDateFormat
import java.util.Calendar
import java.util.Date
import org.sheprd.model.EntryKind
import org.sheprd.model.Tool
import org.sheprd.model.TurnEnd
import org.sheprd.remote.ui.design.Tokens
import org.sheprd.remote.ui.design.current

private data class TurnTimes(val end: String, val range: String)

@Composable
private fun turnTimes(summary: EntryKind.TurnEntry): TurnTimes? {
    val end = summary.endedMs ?: return null
    if (summary.durationMs !in 0..end) return null
    val context = LocalContext.current
    val locale = LocalConfiguration.current.locales[0]
    val clock24 = DateFormat.is24HourFormat(context)
    return remember(end, summary.durationMs, locale, clock24) {
        val start = end - summary.durationMs
        val time = DateFormat.getTimeFormat(context)
        val day = SimpleDateFormat(DateFormat.getBestDateTimePattern(locale, "MMMd"), locale)
        val a = Calendar.getInstance().apply { timeInMillis = start }
        val b = Calendar.getInstance().apply { timeInMillis = end }
        val sameDay = a[Calendar.YEAR] == b[Calendar.YEAR] && a[Calendar.DAY_OF_YEAR] == b[Calendar.DAY_OF_YEAR]
        val finish = time.format(Date(end))
        val last = if (sameDay) finish else "${day.format(Date(end))}, $finish"
        TurnTimes(finish, "${day.format(Date(start))}, ${time.format(Date(start))} → $last")
    }
}

/** The status describes the response, independent of checks or file review. */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
internal fun TurnCompletion(summary: EntryKind.TurnEntry, tools: List<Tool>, review: (() -> Unit)? = null) {
    val times = turnTimes(summary)
    val details = times != null || tools.isNotEmpty() || summary.tokens != null || review != null
    var expanded by rememberSaveable { mutableStateOf(false) }
    var steps by rememberSaveable { mutableStateOf(false) }
    val (text, icon, ink) = when (summary.end) {
        TurnEnd.DONE -> Triple("Finished in", Icons.Rounded.CheckCircle, Tokens.StatusInk.done)
        TurnEnd.CANCELLED -> Triple("Cancelled after", Icons.Rounded.PauseCircle, Tokens.StatusInk.working)
        TurnEnd.LIMIT -> Triple("Limit reached after", Icons.Rounded.PauseCircle, Tokens.StatusInk.working)
        TurnEnd.REFUSED -> Triple("Refused after", Icons.Rounded.Cancel, Tokens.StatusInk.blocked)
        TurnEnd.FAILED -> Triple("Failed after", Icons.Rounded.Cancel, Tokens.StatusInk.blocked)
        TurnEnd.OTHER -> Triple("Ended after", Icons.Rounded.RemoveCircle, Tokens.StatusInk.unknown)
    }
    val muted = MaterialTheme.colorScheme.onSurfaceVariant
    val requester = remember { BringIntoViewRequester() }
    var reveal by remember { mutableStateOf(false) }
    if (reveal && expanded) {
        LaunchedEffect(Unit) {
            withFrameNanos { }
            requester.bringIntoView()
            reveal = false
        }
    }
    Column(Modifier.fillMaxWidth().bringIntoViewRequester(requester)) {
        val toggle = if (details) Modifier
            .clickable(role = Role.Button) { expanded = !expanded; reveal = expanded }
            .semantics { stateDescription = if (expanded) "Expanded" else "Collapsed" }
            .heightIn(min = Tokens.Size.tapTargetAndroid) else Modifier
        Row(Modifier.fillMaxWidth().then(toggle), verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(Tokens.Space.s)) {
            Icon(icon, null, Modifier.size(20.dp), tint = ink.current)
            Text("$text ${formatTurnDuration(summary.durationMs)}", style = MaterialTheme.typography.bodyMedium,
                fontWeight = FontWeight.SemiBold, color = ink.current, modifier = Modifier.weight(1f, fill = false))
            if (!expanded && times != null) Text("· ${times.end}", style = MaterialTheme.typography.bodyMedium, color = muted)
            if (details) Icon(if (expanded) Icons.Rounded.ExpandMore else Icons.AutoMirrored.Rounded.KeyboardArrowRight,
                null, Modifier.size(20.dp), tint = muted)
        }
        if (details && expanded) {
            Row(Modifier.padding(start = Tokens.Space.xxl).height(IntrinsicSize.Min)) {
                VerticalDivider()
                Column(Modifier.padding(start = Tokens.Space.l), verticalArrangement = Arrangement.spacedBy(Tokens.Space.xs)) {
                    if (times != null) Text(times.range, color = muted, style = MaterialTheme.typography.bodyMedium)
                    summary.tokens?.let { Text("${formatCompactCount(it.total)} tokens", color = muted, style = MaterialTheme.typography.bodyMedium) }
                    if (tools.isNotEmpty()) {
                        TextButton(onClick = { steps = true }, contentPadding = PaddingValues(0.dp)) {
                            Icon(Icons.AutoMirrored.Rounded.ListAlt, null, Modifier.size(18.dp))
                            Spacer(Modifier.width(Tokens.Space.s))
                            Text(if (tools.size == 1) "View 1 step" else "View ${tools.size} steps")
                            Icon(Icons.AutoMirrored.Rounded.KeyboardArrowRight, null, Modifier.size(18.dp))
                        }
                    }
                    if (review != null) {
                        TextButton(onClick = review, contentPadding = PaddingValues(0.dp)) {
                            Icon(Icons.Rounded.Difference, null, Modifier.size(18.dp))
                            Spacer(Modifier.width(Tokens.Space.s))
                            Text("Review changes")
                            Icon(Icons.AutoMirrored.Rounded.KeyboardArrowRight, null, Modifier.size(18.dp))
                        }
                    }
                }
            }
        }
    }
    if (steps && tools.isNotEmpty()) {
        ModalBottomSheet(onDismissRequest = { steps = false }) {
            Row(Modifier.fillMaxWidth().padding(horizontal = Tokens.Space.xl), verticalAlignment = Alignment.CenterVertically) {
                Text("Turn steps", Modifier.weight(1f), style = MaterialTheme.typography.titleLarge)
                TextButton(onClick = { steps = false }) { Text("Done") }
            }
            LazyColumn(contentPadding = PaddingValues(Tokens.Space.xl), verticalArrangement = Arrangement.spacedBy(Tokens.Space.xl)) {
                items(tools) { ToolStepDetail(it) }
            }
        }
    }
}
