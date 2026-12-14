package org.sheprd.remote.ui.settings

import androidx.compose.runtime.Composable
import androidx.compose.runtime.Stable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.saveable.Saver
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import org.sheprd.model.UsageRange
import org.sheprd.model.UsageSummary
import org.sheprd.model.YouRange
import org.sheprd.model.YouSummary
import org.sheprd.remote.data.MachineState

/**
 * What the Usage screen shows, shared with its top bar's Share on X action so
 * the card is of exactly what is on screen: the tab, the You range and
 * computer, and the Cost and Tokens range and machine.
 */
@Stable
class UsageShareSelection(
    view: UsageView = UsageView.COST,
    youRange: YouRange = YouRange.DEFAULT,
    youChoice: String? = null,
    costRange: UsageRange = UsageRange.DEFAULT,
    costHost: String? = null,
) {
    var view by mutableStateOf(view)
    var youRange by mutableStateOf(youRange)

    /** The You tab's pick: a computer's device, [ALL_COMPUTERS], or null for the default (all of them when there are several). */
    var youChoice by mutableStateOf(youChoice)
    var costRange by mutableStateOf(costRange)

    /** The Cost and Tokens machine filter, or null for all machines. */
    var costHost by mutableStateOf(costHost)

    companion object {
        /** The You tab's pick that adds up every computer. */
        const val ALL_COMPUTERS = "*all*"

        val Saver: Saver<UsageShareSelection, List<String>> = Saver(
            save = { listOf(it.view.name, it.youRange.wire, it.youChoice.orEmpty(), it.costRange.wire, it.costHost.orEmpty()) },
            restore = {
                UsageShareSelection(
                    view = UsageView.entries.firstOrNull { view -> view.name == it.getOrNull(0) } ?: UsageView.COST,
                    youRange = YouRange.of(it.getOrNull(1).orEmpty()) ?: YouRange.DEFAULT,
                    youChoice = it.getOrNull(2)?.takeIf(String::isNotEmpty),
                    costRange = UsageRange.of(it.getOrNull(3).orEmpty()) ?: UsageRange.DEFAULT,
                    costHost = it.getOrNull(4)?.takeIf(String::isNotEmpty),
                )
            },
        )
    }
}

@Composable
fun rememberUsageShareSelection(): UsageShareSelection = rememberSaveable(saver = UsageShareSelection.Saver) { UsageShareSelection() }

/** What the You tab shows: one computer's summary, or, with a null [device], every computer's added up. */
internal data class YouScope(val device: String?, val name: String, val online: Boolean) {
    val all: Boolean
        get() = device == null

    /** Failed refreshes leave the last good summary available for sharing. */
    fun cached(entries: Map<UsageYouKey, UsageLoadEntry<YouSummary>>, range: YouRange, devices: List<String>): YouSummary? =
        if (device == null) UsageYouStore.combined(entries, range, devices).summary else entries[UsageYouKey(device, range)]?.summary
}

/** The name a sum of every computer goes by in notes and the share sheet. */
internal const val ALL_COMPUTERS_NAME = "your computers"

/**
 * Resolves the You tab's [choice] over [machines]: every computer when there
 * are several and none in particular was picked, else the picked computer, the
 * first online one, or the first. Null without computers.
 */
internal fun youScope(machines: List<MachineState>, choice: String?, isOnline: (MachineState) -> Boolean): YouScope? {
    if (machines.isEmpty()) return null
    val several = machines.size > 1
    if (several && (choice == null || choice == UsageShareSelection.ALL_COMPUTERS)) {
        return YouScope(null, ALL_COMPUTERS_NAME, machines.any(isOnline))
    }
    val machine = machines.firstOrNull { it.computer.device == choice }
        ?: machines.firstOrNull(isOnline)
        ?: machines.first()
    return YouScope(machine.computer.device, machine.computer.name, isOnline(machine))
}

/** The selected usage and the online computers available to builds without a local renderer. */
internal data class CostShown(val summary: UsageSummary, val targets: List<String>, val name: String)

/** Resolves the Cost and Tokens tabs' [range] and [host] over [machines], as the page does. */
internal fun costShown(
    entries: Map<UsageActivityKey, UsageActivityEntry>,
    machines: List<MachineState>,
    range: UsageRange,
    host: String?,
    isOnline: (MachineState) -> Boolean,
): CostShown? {
    if (machines.isEmpty()) return null
    val devices = machines.map { it.computer.device }
    val online = machines.filter(isOnline).map { it.computer.device }
    val several = machines.size > 1
    if (several && host == null) {
        val summary = UsageActivityStore.combined(entries, range, devices).summary ?: return null
        return CostShown(summary, online, ALL_COMPUTERS_NAME)
    }
    val machine = if (several) {
        val owner = host?.let { UsageActivityStore.owner(entries, it, range, devices) } ?: return null
        machines.firstOrNull { it.computer.device == owner } ?: return null
    } else {
        machines.first()
    }
    val device = machine.computer.device
    val summary = entries[UsageActivityKey(device, range, host)]?.summary ?: return null
    return CostShown(summary, online.filter { it == device }, machine.computer.name)
}
