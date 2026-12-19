package org.sheprd.remote.ui.settings.vault

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.itemsIndexed
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.rounded.Add
import androidx.compose.material.icons.rounded.ChevronRight
import androidx.compose.material.icons.rounded.Fingerprint
import androidx.compose.material.icons.rounded.Key
import androidx.compose.material.icons.rounded.LockReset
import androidx.compose.material.icons.rounded.WarningAmber
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Button
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import org.sheprd.remote.ui.design.Pill
import org.sheprd.remote.ui.design.PillStyle
import org.sheprd.remote.ui.design.SettingsBannerCard
import org.sheprd.remote.ui.design.SettingsCardItem
import org.sheprd.remote.ui.design.SettingsExpressiveGroup
import org.sheprd.remote.ui.design.SettingsFootnote
import org.sheprd.remote.ui.design.SettingsIconTile
import org.sheprd.remote.ui.design.SettingsItemPosition
import org.sheprd.remote.ui.design.SettingsSectionHeader
import org.sheprd.remote.ui.design.settingsPositionFor
import org.sheprd.remote.ui.settings.SettingsAccents
import org.sheprd.remote.vault.VaultBiometricAvailability
import org.sheprd.remote.vault.VaultBusy
import org.sheprd.remote.vault.VaultFailure
import org.sheprd.remote.vault.VaultPhase
import org.sheprd.remote.vault.VaultUiState
import org.sheprd.vault.VaultEntry

@Composable
internal fun VaultListContent(
    state: VaultUiState,
    availability: VaultBiometricAvailability,
    computers: List<VaultComputer>,
    nowSeconds: Long,
    onCreate: () -> Unit,
    onAdd: () -> Unit,
    onOpen: (String) -> Unit,
    onEnroll: () -> Unit,
    onReset: () -> Unit,
    onDismissFailure: () -> Unit,
    syncEnabled: Boolean = false,
    syncSection: @Composable () -> Unit = {},
) {
    var confirmReset by remember { mutableStateOf(false) }
    val names = remember(computers) { computers.associate { it.device to it.name } }
    val busy = state.busy

    LazyColumn(
        modifier = Modifier.fillMaxSize(),
        contentPadding = PaddingValues(horizontal = 16.dp, vertical = 8.dp),
        verticalArrangement = Arrangement.spacedBy(2.dp),
    ) {
        val phase = state.phase
        val needsBiometric = availability != VaultBiometricAvailability.READY &&
            (phase is VaultPhase.Absent || phase is VaultPhase.Ready)
        if (needsBiometric) {
            item(key = "biometric") {
                BiometricBanner(canEnroll = availability == VaultBiometricAvailability.NONE_ENROLLED, onEnroll = onEnroll)
                Spacer(Modifier.height(8.dp))
            }
        }
        state.failure?.let { failure ->
            if (failure !is VaultFailure.Invalid && !(needsBiometric && failure is VaultFailure.NoStrongBiometric)) {
                item(key = "failure") {
                    FailureBanner(failure, onEnroll = onEnroll, onDismiss = onDismissFailure)
                    Spacer(Modifier.height(8.dp))
                }
            }
        }
        when (phase) {
            VaultPhase.Loading -> item(key = "loading") {
                Box(Modifier.fillMaxWidth().padding(32.dp), contentAlignment = Alignment.Center) {
                    CircularProgressIndicator(Modifier.size(28.dp))
                }
            }

            VaultPhase.Absent -> item(key = "intro") {
                IntroCard(
                    creating = busy?.action == VaultBusy.Action.CREATING,
                    enabled = busy == null && availability == VaultBiometricAvailability.READY,
                    onCreate = onCreate,
                )
            }

            is VaultPhase.Invalidated -> item(key = "invalidated") {
                SettingsBannerCard(
                    icon = Icons.Rounded.WarningAmber,
                    tint = MaterialTheme.colorScheme.error,
                    title = "These values can't be recovered",
                    body = "The fingerprints or faces on this phone changed, so Android erased the key that sealed " +
                        "the vault. Rotate these secrets at their providers, then reset the vault." +
                        if (phase.names.isEmpty()) "" else "\n\n" + phase.names.joinToString("\n"),
                    actionLabel = if (busy?.action == VaultBusy.Action.RESETTING) "Resetting…" else "Reset Vault",
                    onAction = { if (busy == null) confirmReset = true },
                )
            }

            is VaultPhase.Broken -> item(key = "broken") {
                SettingsBannerCard(
                    icon = Icons.Rounded.WarningAmber,
                    tint = MaterialTheme.colorScheme.error,
                    title = "The vault can't be read",
                    body = phase.message,
                    actionLabel = if (busy?.action == VaultBusy.Action.RESETTING) "Resetting…" else "Reset Vault",
                    onAction = { if (busy == null) confirmReset = true },
                )
            }

            VaultPhase.Ready -> {
                item(key = "vault-sync") { syncSection() }
                item(key = "header") {
                    Row(verticalAlignment = Alignment.CenterVertically) {
                        Box(Modifier.weight(1f)) { SettingsSectionHeader(title = "Secrets") }
                        TextButton(onClick = onAdd, enabled = busy == null) {
                            Icon(Icons.Rounded.Add, contentDescription = null, modifier = Modifier.size(18.dp))
                            Spacer(Modifier.size(6.dp))
                            Text("Add")
                        }
                    }
                }
                val entries = state.file.entries.sortedBy { it.name.lowercase() }
                if (entries.isEmpty()) {
                    item(key = "empty") {
                        SettingsFootnote("No secrets yet. Add API keys and tokens here; values stay sealed on this phone.")
                    }
                }
                itemsIndexed(entries, key = { _, entry -> entry.id }) { index, entry ->
                    SettingsExpressiveGroup {
                        VaultRow(
                            entry = entry,
                            syncEnabled = syncEnabled,
                            scope = VaultFormatting.scopeSummary(entry.scope, names),
                            updated = VaultFormatting.updated(entry.updated, nowSeconds),
                            index = index,
                            count = entries.size,
                            onClick = { onOpen(entry.id) },
                        )
                    }
                }
                item(key = "footnote") {
                    Spacer(Modifier.height(8.dp))
                    SettingsFootnote(
                        "Values are sealed with a key only your fingerprint or face unlocks. Names, labels, and scopes " +
                            "stay readable without it.",
                    )
                }
            }
        }
        item(key = "bottom") { Spacer(Modifier.height(32.dp)) }
    }

    if (confirmReset) {
        AlertDialog(
            onDismissRequest = { confirmReset = false },
            icon = { Icon(Icons.Rounded.LockReset, contentDescription = null) },
            title = { Text("Reset Vault?") },
            text = { Text("This deletes every secret in the vault on this phone. It cannot be undone.") },
            confirmButton = {
                TextButton(onClick = {
                    confirmReset = false
                    onReset()
                }) { Text("Reset", color = MaterialTheme.colorScheme.error) }
            },
            dismissButton = { TextButton(onClick = { confirmReset = false }) { Text("Cancel") } },
        )
    }
}

@Composable
private fun VaultRow(entry: VaultEntry, syncEnabled: Boolean, scope: String, updated: String, index: Int, count: Int, onClick: () -> Unit) {
    SettingsCardItem(position = settingsPositionFor(index, count), onClick = onClick) {
        Row(
            modifier = Modifier.fillMaxWidth().padding(horizontal = 16.dp, vertical = 12.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(14.dp),
        ) {
            SettingsIconTile(icon = Icons.Rounded.Key, tint = SettingsAccents.Privacy)
            Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
                Text(
                    text = entry.name,
                    style = MaterialTheme.typography.bodyLarge,
                    fontWeight = FontWeight.Medium,
                    fontFamily = FontFamily.Monospace,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                )
                Pill(entry.syncLabel(syncEnabled), style = PillStyle.NEUTRAL)
                if (entry.label.isNotBlank()) {
                    Text(entry.label, style = MaterialTheme.typography.bodyMedium, maxLines = 1, overflow = TextOverflow.Ellipsis)
                }
                Text(
                    text = "$scope · $updated",
                    style = MaterialTheme.typography.bodySmall,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                )
            }
            Icon(
                Icons.Rounded.ChevronRight,
                contentDescription = null,
                tint = MaterialTheme.colorScheme.onSurfaceVariant.copy(alpha = 0.65f),
                modifier = Modifier.size(20.dp),
            )
        }
    }
}

@Composable
private fun IntroCard(creating: Boolean, enabled: Boolean, onCreate: () -> Unit) {
    SettingsCardItem(position = SettingsItemPosition.SINGLE) {
        Column(Modifier.padding(20.dp), verticalArrangement = Arrangement.spacedBy(12.dp)) {
            SettingsIconTile(icon = Icons.Rounded.Key, tint = SettingsAccents.Privacy, size = 48.dp)
            Text("Keep secrets on this phone", style = MaterialTheme.typography.titleMedium, fontWeight = FontWeight.SemiBold)
            Text(
                "Store API keys and tokens, sealed with a key only your fingerprint or face unlocks. " +
                    "There is no PIN fallback, and the vault is never backed up with the phone.",
                style = MaterialTheme.typography.bodyMedium,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
            )
            Button(onClick = onCreate, enabled = enabled && !creating) {
                if (creating) {
                    CircularProgressIndicator(Modifier.size(16.dp), strokeWidth = 2.dp)
                    Spacer(Modifier.size(8.dp))
                    Text("Creating…")
                } else {
                    Icon(Icons.Rounded.Fingerprint, contentDescription = null, modifier = Modifier.size(18.dp))
                    Spacer(Modifier.size(8.dp))
                    Text("Create Vault")
                }
            }
        }
    }
}

@Composable
internal fun BiometricBanner(canEnroll: Boolean, onEnroll: () -> Unit) {
    SettingsBannerCard(
        icon = Icons.Rounded.Fingerprint,
        tint = SettingsAccents.Warning,
        title = if (canEnroll) "Add a fingerprint or face" else "This phone can't hold a vault",
        body = if (canEnroll) {
            "The vault opens only with a strong biometric, never with the PIN alone. Enroll one in Android Settings."
        } else {
            "The vault needs a strong fingerprint or face sensor, and this phone has none available."
        },
        actionLabel = if (canEnroll) "Set Up Biometrics" else null,
        onAction = if (canEnroll) onEnroll else null,
    )
}

@Composable
internal fun FailureBanner(failure: VaultFailure, onEnroll: () -> Unit, onDismiss: () -> Unit) {
    when (failure) {
        is VaultFailure.NoStrongBiometric -> BiometricBanner(failure.canEnroll, onEnroll)
        is VaultFailure.Message -> SettingsBannerCard(
            icon = Icons.Rounded.WarningAmber,
            tint = MaterialTheme.colorScheme.error,
            title = "Vault error",
            body = failure.text,
            actionLabel = "Dismiss",
            onAction = onDismiss,
        )
        is VaultFailure.Invalid -> Unit
    }
}
