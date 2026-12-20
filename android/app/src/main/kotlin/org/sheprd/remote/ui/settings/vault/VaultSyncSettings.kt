package org.sheprd.remote.ui.settings.vault

import androidx.compose.foundation.layout.Column
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.rounded.Sync
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.platform.LocalContext
import androidx.lifecycle.compose.LifecycleResumeEffect
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.Job
import kotlinx.coroutines.launch
import org.sheprd.remote.SheprdApp
import org.sheprd.remote.ui.design.ButtonRole
import org.sheprd.remote.ui.design.Pill
import org.sheprd.remote.ui.design.PillStyle
import org.sheprd.remote.ui.design.SettingsFootnote
import org.sheprd.remote.ui.design.SettingsItemPosition
import org.sheprd.remote.ui.design.SettingsSectionHeader
import org.sheprd.remote.ui.design.SettingsSwitchRow
import org.sheprd.remote.ui.design.SheprdButton
import org.sheprd.remote.vault.VaultAuthorizer
import org.sheprd.remote.vault.VaultController
import org.sheprd.remote.vault.VaultDestination
import org.sheprd.remote.vault.vaultSyncPull
import org.sheprd.vault.SyncMode
import org.sheprd.vault.SyncPullQuery
import org.sheprd.vault.VaultDelivery
import org.sheprd.vault.VaultEntry

internal fun VaultEntry.syncLabel(enabled: Boolean): String = when (val mode = sync) {
    SyncMode.Replicate -> if (enabled) "Synced" else "Local"
    is SyncMode.BrokeredLease -> "Leased from ${mode.refreshOwner}"
    SyncMode.LocalOnly -> "Local"
}

@Composable
internal fun VaultSyncSettings(enabled: Boolean, toggle: (Boolean) -> Unit) {
    val fleet = SheprdApp.from(LocalContext.current).fleet
    val scope = rememberCoroutineScope()
    var checking by remember { mutableStateOf(false) }
    var status by remember { mutableStateOf("") }
    suspend fun check() {
        if (checking || !enabled) return
        val membership = fleet.state.value.fleetStatus
        val member = membership.myMemberId
        val device = membership.throughDevice
        if (!membership.admitted || member == null || device == null) {
            status = "Join a fleet first."
            return
        }
        checking = true
        status = "Checking for sealed updates…"
        try {
            val (client, bearer) = fleet.sessionFor(device)
            val reply = client.vaultSyncPull(SyncPullQuery(member), bearer)
            // Only acknowledge after authenticating, merging and committing.
            status = when {
                reply.resyncRequired -> "A new snapshot is required."
                reply.envelopes.isEmpty() -> "No sealed updates waiting."
                else -> "Sealed updates waiting for vault key setup. No changes applied."
            }
        } catch (e: CancellationException) {
            throw e
        } catch (_: Exception) {
            status = "Couldn’t check for updates. Connect to your fleet and retry."
        } finally {
            checking = false
        }
    }
    LaunchedEffect(enabled) { check() }
    Column {
        SettingsSectionHeader(title = "Vault Sync")
        SettingsSwitchRow(
            icon = Icons.Rounded.Sync,
            tint = MaterialTheme.colorScheme.primary,
            title = "Sync with fleet",
            checked = enabled,
            position = SettingsItemPosition.SINGLE,
            onCheckedChange = toggle,
            enabled = !checking,
        )
        SheprdButton("Sync now", onClick = { scope.launch { check() } }, role = ButtonRole.QUIET, enabled = enabled && !checking)
        if (enabled) {
            SettingsFootnote("Badges show the sharing policy. This phone checks for updates but cannot apply them until its vault key is registered.")
            if (status.isNotEmpty()) SettingsFootnote(status)
        }
    }
}

@Composable
internal fun VaultLocations(
    entry: VaultEntry,
    controller: VaultController,
    authorizer: VaultAuthorizer,
    syncEnabled: Boolean,
    saved: Boolean,
) {
    val fleet = SheprdApp.from(LocalContext.current).fleet
    val scope = rememberCoroutineScope()
    var confirm by remember { mutableStateOf(false) }
    var active by remember { mutableStateOf(false) }
    var running by remember { mutableStateOf<Job?>(null) }
    var results by remember(entry.id) { mutableStateOf(emptyMap<String, String>()) }
    val copies = entry.deliveries.filter { it.entryId == entry.id && it.state == VaultDelivery.State.WRITTEN }
    fun computer(record: VaultDelivery) = fleet.state.value.machines.firstOrNull { it.computer.device == record.computer }?.computer
    fun title(record: VaultDelivery) = "${computer(record)?.name ?: record.computer} · ${record.dest}"
    fun rotate(remove: Boolean) {
        if (!active || running != null) return
        val jobs = copies.map { copy ->
            val pin = copy.fingerprint ?: computer(copy)?.fingerprint?.hex.orEmpty()
            VaultDestination(entry.id, copy.computer, pin, copy, remove)
        }
        results = emptyMap()
        running = scope.launch {
            try {
                controller.runBatch(jobs, fleet, authorizer) { index, result ->
                    results = results + ("${title(copies[index])} · ${index + 1}" to result.title)
                }
            } catch (e: CancellationException) {
                results = mapOf("Paused" to "Retry remaining copies.")
                throw e
            } catch (_: Exception) {
                results = mapOf("Couldn’t complete the request" to "Try again.")
            } finally {
                running = null
            }
        }
    }
    LifecycleResumeEffect(entry.id) {
        active = true
        onPauseOrDispose {
            active = false
            running?.cancel()
        }
    }
    Pill(entry.syncLabel(syncEnabled), style = PillStyle.NEUTRAL)
    if (copies.isEmpty() && results.isEmpty()) return
    SettingsSectionHeader(title = "Delivery locations")
    copies.forEach { Text("${title(it)} · #${it.generation}") }
    results.forEach { (place, result) -> SettingsFootnote("$place · $result") }
    if (running != null) SettingsFootnote("Contacting computers…")
    if (copies.isEmpty()) return
    if (!saved) SettingsFootnote("Save your changes before updating copies.")
    val enabled = active && running == null && saved
    SheprdButton("Update everywhere", onClick = { rotate(false) }, role = ButtonRole.SECONDARY, enabled = enabled && entry.canSend)
    SheprdButton("Remove everywhere", onClick = { confirm = true }, role = ButtonRole.DESTRUCTIVE, enabled = enabled)
    if (confirm) {
        AlertDialog(
            onDismissRequest = { confirm = false },
            title = { Text("Remove all delivered copies?") },
            text = { Text("The vault entry and newer copies will stay.") },
            confirmButton = {
                SheprdButton("Remove everywhere", onClick = { confirm = false; rotate(true) }, role = ButtonRole.DESTRUCTIVE)
            },
            dismissButton = { SheprdButton("Cancel", onClick = { confirm = false }, role = ButtonRole.QUIET) },
        )
    }
}
