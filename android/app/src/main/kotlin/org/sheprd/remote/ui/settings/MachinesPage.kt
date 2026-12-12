package org.sheprd.remote.ui.settings

import androidx.compose.foundation.Canvas
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.LinearProgressIndicator
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.SegmentedButton
import androidx.compose.material3.SegmentedButtonDefaults
import androidx.compose.material3.SingleChoiceSegmentedButtonRow
import androidx.compose.material3.Text
import androidx.compose.material3.pulltorefresh.PullToRefreshBox
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.geometry.CornerRadius
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import kotlinx.coroutines.coroutineScope
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import org.sheprd.model.LoadHistory
import org.sheprd.model.UsageRange
import org.sheprd.remote.data.FleetController
import org.sheprd.remote.data.MachineLinkState
import org.sheprd.remote.data.MachineState
import org.sheprd.remote.data.loadHistory
import org.sheprd.remote.ui.design.Tokens
import org.sheprd.remote.ui.design.current

private data class HistoryKey(val device: String, val range: UsageRange)

private class MachineHistory(
    val read: suspend (String, UsageRange) -> Result<LoadHistory>,
) : UsageLoadStore<HistoryKey, LoadHistory>("Could not read machine history") {
    suspend fun load(key: HistoryKey) = fetchInto(key) { read(key.device, key.range) }
}

private enum class LoadLayout(val label: String) { BARS("Bars"), LINES("Lines"), HEATMAP("Heatmap") }

@Composable
internal fun MachinesPage(fleet: FleetController) {
    val state by fleet.state.collectAsState()
    val read = remember(fleet, state.demoMode) { fleet::loadHistory }
    MachinesPage(state.machines, state.demoMode, read)
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
internal fun MachinesPage(
    machines: List<MachineState>,
    demo: Boolean,
    read: suspend (String, UsageRange) -> Result<LoadHistory>,
) {
    val online = machines.filter { demo || it.status == MachineLinkState.ONLINE }.map { it.computer.device }
    val store = remember(read, demo) { MachineHistory(read) }
    val entries by store.entries.collectAsState()
    var range by rememberSaveable { mutableStateOf(UsageRange.MONTH) }
    var layout by rememberSaveable { mutableStateOf(LoadLayout.HEATMAP) }
    var refresh by remember { mutableIntStateOf(0) }
    // Changing the chart leaves the daily history request for advice running.
    for (period in setOf(UsageRange.MONTH, range)) {
        LaunchedEffect(online, period, refresh, store) {
            if (online.isEmpty()) return@LaunchedEffect
            while (true) {
                coroutineScope {
                    online.forEach { device -> launch { store.load(HistoryKey(device, period)) } }
                }
                delay(300_000)
            }
        }
    }
    PullToRefreshBox(
        isRefreshing = refresh > 0 && online.any { entries[HistoryKey(it, range)]?.loading == true },
        onRefresh = { refresh++ },
    ) {
        LazyColumn(
            contentPadding = PaddingValues(Tokens.Space.xl),
            verticalArrangement = Arrangement.spacedBy(Tokens.Space.l),
        ) {
            item {
                SingleChoiceSegmentedButtonRow(Modifier.fillMaxWidth()) {
                    UsageRange.entries.forEachIndexed { index, option ->
                        SegmentedButton(
                            selected = range == option,
                            onClick = { range = option },
                            shape = SegmentedButtonDefaults.itemShape(index, UsageRange.entries.size),
                            label = { Text(option.label) },
                        )
                    }
                }
                SingleChoiceSegmentedButtonRow(Modifier.fillMaxWidth()) {
                    LoadLayout.entries.forEachIndexed { index, option ->
                        SegmentedButton(
                            selected = layout == option,
                            onClick = { layout = option },
                            shape = SegmentedButtonDefaults.itemShape(index, LoadLayout.entries.size),
                            label = { Text(option.label) },
                        )
                    }
                }
                Text(
                    "Oldest first · Amber from 65%, red from 85%. Gaps mean no samples.",
                    style = MaterialTheme.typography.bodySmall,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                )
            }
            if (machines.isEmpty()) item { NoticeCard("Pair a computer to see CPU and memory history.") }
            items(machines, key = { it.computer.device }) { machine ->
                val device = machine.computer.device
                val entry = entries[HistoryKey(device, range)]
                val daily = entries[HistoryKey(device, UsageRange.MONTH)]
                val issue = when {
                    device !in online -> if (entry?.summary == null) "Offline" else "Offline · Last recorded history"
                    entry?.tooOld == true -> "Update Sheprd on this computer to read its history."
                    else -> entry?.error
                }
                UsageCard(title = machine.computer.name) {
                    if (issue != null) Text(issue, style = MaterialTheme.typography.bodySmall)
                    if (entry?.loading == true && entry.summary == null) LinearProgressIndicator(Modifier.fillMaxWidth())
                    entry?.summary?.let { history ->
                        val advice = when {
                            device !in online || entry.tooOld -> null
                            daily?.loading == true && daily.summary == null -> "Reading daily peaks…"
                            daily?.error != null || daily?.tooOld == true || daily?.summary == null ->
                                "Daily history unavailable for hardware advice."
                            else -> daily.summary.advice()
                        }
                        MachineReadings(history, layout, advice)
                    }
                }
            }
        }
    }
}

@Composable
private fun MachineReadings(history: LoadHistory, layout: LoadLayout, advice: String?) {
    val low = Tokens.Status.done.current
    val warm = Tokens.Status.working.current
    val high = Tokens.Status.blocked.current
    val empty = MaterialTheme.colorScheme.outlineVariant
    val style = MaterialTheme.typography.labelMedium
    Column(verticalArrangement = Arrangement.spacedBy(Tokens.Space.m)) {
        for ((name, values) in listOf("CPU" to history.cpu, "Memory" to history.memory)) {
            val peak = values.filterNotNull().maxOrNull()
            Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.SpaceBetween) {
                Text(name, style = MaterialTheme.typography.titleSmall)
                Text(peak?.let { "Peak $it%" } ?: "No samples", style = style)
            }
            val rows = if (layout == LoadLayout.HEATMAP) (values.size + 15).div(16).coerceAtLeast(1) else 1
            val columns = ((values.size + rows - 1) / rows).coerceAtLeast(1)
            Canvas(
                Modifier.fillMaxWidth().height(Tokens.Size.tapTargetAndroid)
                    .semantics { contentDescription = values.joinToString { it?.let { v -> "$v%" } ?: "No data" } },
            ) {
                val step = size.width / columns
                val row = size.height / rows
                val gap = Tokens.Space.xxs.toPx().coerceAtMost(step / 3)
                var previous: Offset? = null
                values.forEachIndexed { index, value ->
                    val color = when {
                        value == null -> empty
                        value >= 85 -> high
                        value >= 65 -> warm
                        else -> low
                    }
                    val x = index % columns * step
                    val y = index / columns * row
                    val fraction = (value ?: 0) / 100f
                    when (layout) {
                        LoadLayout.HEATMAP -> drawRoundRect(
                            if (value == null) empty else color.copy(alpha = 0.38f + 0.62f * fraction),
                            Offset(x, y), Size(step - gap, row - gap), CornerRadius(gap),
                        )
                        LoadLayout.BARS -> if (value != null) {
                            val height = (row * fraction).coerceAtLeast(gap)
                            drawRect(color, Offset(x, row - height), Size(step - gap, height))
                        }
                        LoadLayout.LINES -> {
                            val point = value?.let { Offset(x + step / 2, gap + (row - 2 * gap) * (1f - fraction)) }
                            if (point != null) {
                                previous?.let { drawLine(color, it, point, gap) }
                                drawCircle(color, gap, point)
                            }
                            previous = point
                        }
                    }
                }
            }
        }
        Text("Busiest half hour per ${history.stepLabel}", style = style, color = MaterialTheme.colorScheme.onSurfaceVariant)
        if (advice != null) Text(advice, style = MaterialTheme.typography.bodyMedium)
    }
}
