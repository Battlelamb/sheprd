package org.sheprd.remote.ui.ssh

import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.rounded.Cancel
import androidx.compose.material.icons.rounded.CheckCircle
import androidx.compose.material.icons.rounded.GppBad
import androidx.compose.material.icons.rounded.RadioButtonUnchecked
import androidx.compose.material.icons.rounded.VerifiedUser
import androidx.compose.material.icons.rounded.Warning
import androidx.compose.material3.Icon
import androidx.compose.material3.LinearProgressIndicator
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import org.sheprd.fleetlog.SshInstallSnapshot
import org.sheprd.fleetlog.SshInstallStep
import org.sheprd.fleetlog.SshStepState
import org.sheprd.remote.ssh.HostKeyMismatchAlert
import org.sheprd.remote.ssh.PendingHostKeyTrust
import org.sheprd.remote.ssh.SshInstallUiState
import org.sheprd.remote.ui.design.BannerCard
import org.sheprd.remote.ui.design.ButtonRole
import org.sheprd.remote.ui.design.SettingsCardItem
import org.sheprd.remote.ui.design.SettingsItemPosition
import org.sheprd.remote.ui.design.SheprdButton
import org.sheprd.remote.ui.design.Tokens
import org.sheprd.remote.ui.design.WorkingOrbit
import org.sheprd.remote.ui.design.current

@Composable
internal fun SshInstallStatus(
    ui: SshInstallUiState,
    onTrustHostKey: () -> Unit,
    onReplaceHostKey: () -> Unit,
    onDismissTrust: () -> Unit,
    onOpenLog: () -> Unit,
    onCancel: () -> Unit,
) {
    Column(Modifier.fillMaxWidth(), verticalArrangement = Arrangement.spacedBy(Tokens.Space.m)) {
        ui.errorMessage?.let { msg ->
            BannerCard(
                icon = Icons.Rounded.Warning,
                tone = Tokens.Status.blocked.current,
                title = "SSH install failed",
                body = msg,
            )
        }
        ui.completedComputerName?.let { name ->
            BannerCard(
                icon = Icons.Rounded.CheckCircle,
                tone = Tokens.Status.idle.current,
                title = "$name is ready",
                body = if (ui.completedUsedRelay) {
                    "Installed Sheprd and paired over direct HTTPS and encrypted relay."
                } else {
                    "Installed Sheprd and paired over your network."
                },
            )
        }
        ui.pendingTrust?.let { pending ->
            HostKeyTrustCard(pending, onTrust = onTrustHostKey, onCancel = onDismissTrust)
        }
        ui.hostKeyMismatch?.let { mismatch ->
            HostKeyMismatchCard(mismatch, onReplace = onReplaceHostKey, onCancel = onDismissTrust)
        }
        when {
            ui.probingHostKey -> {
                SettingsCardItem(SettingsItemPosition.SINGLE) {
                    Column(
                        modifier = Modifier.padding(Tokens.Space.xl),
                        verticalArrangement = Arrangement.spacedBy(Tokens.Space.m),
                    ) {
                        Row(
                            verticalAlignment = Alignment.CenterVertically,
                            horizontalArrangement = Arrangement.spacedBy(Tokens.Space.m),
                        ) {
                            WorkingOrbit(size = Tokens.Icon.sm)
                            Text("Checking SSH host key fingerprint…", style = MaterialTheme.typography.bodyMedium)
                        }
                        SheprdButton("Cancel", onClick = onCancel, modifier = Modifier.align(Alignment.End), role = ButtonRole.QUIET)
                    }
                }
            }
            ui.isInstalling && ui.snapshot != null -> {
                SshProgressCard(ui.snapshot, ui.elapsedSeconds, onOpenLog = onOpenLog, onCancel = onCancel)
            }
            ui.startingInstall -> {
                SettingsCardItem(SettingsItemPosition.SINGLE) {
                    Column(
                        modifier = Modifier.padding(Tokens.Space.xl),
                        verticalArrangement = Arrangement.spacedBy(Tokens.Space.m),
                    ) {
                        Row(
                            verticalAlignment = Alignment.CenterVertically,
                            horizontalArrangement = Arrangement.spacedBy(Tokens.Space.m),
                        ) {
                            WorkingOrbit(size = Tokens.Icon.sm)
                            Text("Preparing SSH installation…", style = MaterialTheme.typography.bodyMedium)
                        }
                        SheprdButton("Cancel", onClick = onCancel, modifier = Modifier.align(Alignment.End), role = ButtonRole.QUIET)
                    }
                }
            }
        }
    }
}

@Composable
private fun HostKeyTrustCard(
    pending: PendingHostKeyTrust,
    onTrust: () -> Unit,
    onCancel: () -> Unit,
) {
    SettingsCardItem(SettingsItemPosition.SINGLE) {
        Column(
            modifier = Modifier.padding(Tokens.Space.xl),
            verticalArrangement = Arrangement.spacedBy(Tokens.Space.m),
        ) {
            Row(
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(Tokens.Space.s),
            ) {
                Icon(Icons.Rounded.VerifiedUser, contentDescription = null, tint = MaterialTheme.colorScheme.primary)
                Text("Verify host key", style = MaterialTheme.typography.titleMedium, fontWeight = FontWeight.SemiBold)
            }
            Text(
                "First time connecting to ${pending.target.hostKeyId}. Confirm this ${pending.hostKey.algorithm} fingerprint matches the server. Sheprd will pin it locally.",
                style = MaterialTheme.typography.bodySmall,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
            )
            Box(
                modifier = Modifier
                    .fillMaxWidth()
                    .clip(RoundedCornerShape(Tokens.Radius.xs))
                    .background(MaterialTheme.colorScheme.surfaceContainerHighest)
                    .padding(Tokens.Space.m),
            ) {
                Text(
                    pending.hostKey.fingerprintSha256,
                    style = MaterialTheme.typography.labelMedium,
                    fontFamily = FontFamily.Monospace,
                )
            }
            Row(modifier = Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(Tokens.Space.s)) {
                SheprdButton("Cancel", onClick = onCancel, role = ButtonRole.QUIET, modifier = Modifier.weight(1f))
                SheprdButton("Trust & Install", onClick = onTrust, role = ButtonRole.PROMINENT, modifier = Modifier.weight(1f))
            }
        }
    }
}

@Composable
private fun HostKeyMismatchCard(
    mismatch: HostKeyMismatchAlert,
    onReplace: () -> Unit,
    onCancel: () -> Unit,
) {
    SettingsCardItem(SettingsItemPosition.SINGLE) {
        Column(
            modifier = Modifier.padding(Tokens.Space.xl),
            verticalArrangement = Arrangement.spacedBy(Tokens.Space.m),
        ) {
            Row(
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(Tokens.Space.s),
            ) {
                Icon(Icons.Rounded.GppBad, contentDescription = null, tint = Tokens.Status.blocked.current)
                Text(
                    "Host key changed",
                    style = MaterialTheme.typography.titleMedium,
                    fontWeight = FontWeight.SemiBold,
                    color = Tokens.StatusInk.blocked.current,
                )
            }
            Text(
                "The SSH host key for ${mismatch.target.hostKeyId} changed since you pinned it. Only replace it if you intentionally reinstalled or rekeyed this server.",
                style = MaterialTheme.typography.bodySmall,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
            )
            Column(
                modifier = Modifier
                    .fillMaxWidth()
                    .clip(RoundedCornerShape(Tokens.Radius.xs))
                    .background(MaterialTheme.colorScheme.surfaceContainerHighest)
                    .padding(Tokens.Space.m),
                verticalArrangement = Arrangement.spacedBy(Tokens.Space.xs),
            ) {
                Text(
                    "Pinned: ${mismatch.previous.fingerprintSha256}",
                    style = MaterialTheme.typography.labelSmall,
                    fontFamily = FontFamily.Monospace,
                )
                Text(
                    "Now:    ${mismatch.presented.fingerprintSha256}",
                    style = MaterialTheme.typography.labelSmall,
                    fontFamily = FontFamily.Monospace,
                )
            }
            Row(modifier = Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(Tokens.Space.s)) {
                SheprdButton("Cancel", onClick = onCancel, role = ButtonRole.QUIET, modifier = Modifier.weight(1f))
                SheprdButton("Replace Key", onClick = onReplace, role = ButtonRole.DESTRUCTIVE, modifier = Modifier.weight(1f))
            }
        }
    }
}

@Composable
private fun SshProgressCard(
    snapshot: SshInstallSnapshot,
    elapsedSeconds: Int,
    onOpenLog: () -> Unit,
    onCancel: () -> Unit,
) {
    SettingsCardItem(SettingsItemPosition.SINGLE) {
        Column(
            modifier = Modifier.padding(
                start = Tokens.Space.xl,
                end = Tokens.Space.xl,
                top = Tokens.Space.xl,
                bottom = Tokens.Space.xs,
            ),
            verticalArrangement = Arrangement.spacedBy(Tokens.Space.l),
        ) {
            Row(horizontalArrangement = Arrangement.spacedBy(Tokens.Space.l)) {
                Text(
                    snapshot.message,
                    style = MaterialTheme.typography.titleMedium,
                    fontWeight = FontWeight.SemiBold,
                    modifier = Modifier.weight(1f),
                )
                Text(
                    "${elapsedSeconds}s",
                    style = MaterialTheme.typography.labelMedium.copy(fontFeatureSettings = "tnum"),
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                )
            }
            LinearProgressIndicator(progress = { snapshot.progress }, modifier = Modifier.fillMaxWidth())
            snapshot.preflight?.let { pre ->
                Text(
                    "${pre.osPretty} · ${pre.arch} · ${pre.hostname}",
                    style = MaterialTheme.typography.bodySmall,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                )
            }
            Column(verticalArrangement = Arrangement.spacedBy(Tokens.Space.m)) {
                snapshot.steps.forEach { StepRow(it) }
            }
            Row(modifier = Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.SpaceBetween) {
                if (snapshot.logTail.isNotEmpty()) {
                    SheprdButton("Log (${snapshot.logTail.size})", onClick = onOpenLog, role = ButtonRole.QUIET)
                }
                SheprdButton("Cancel install", onClick = onCancel, role = ButtonRole.QUIET)
            }
        }
    }
}

@Composable
private fun StepRow(step: SshInstallStep) {
    val muted = MaterialTheme.colorScheme.onSurfaceVariant
    Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(Tokens.Space.m)) {
        Box(Modifier.size(Tokens.Icon.sm), contentAlignment = Alignment.Center) {
            when (step.state) {
                SshStepState.DONE, SshStepState.SKIPPED ->
                    Icon(Icons.Rounded.CheckCircle, "Done", tint = Tokens.Status.idle.current)
                SshStepState.RUNNING -> WorkingOrbit(size = Tokens.Icon.sm)
                SshStepState.FAILED -> Icon(Icons.Rounded.Cancel, "Failed", tint = Tokens.Status.blocked.current)
                SshStepState.PENDING -> Icon(Icons.Rounded.RadioButtonUnchecked, "Waiting", tint = muted)
            }
        }
        Text(
            step.label,
            style = MaterialTheme.typography.bodyMedium,
            fontWeight = if (step.state == SshStepState.RUNNING) FontWeight.SemiBold else FontWeight.Normal,
            color = when (step.state) {
                SshStepState.RUNNING -> MaterialTheme.colorScheme.onSurface
                SshStepState.FAILED -> Tokens.StatusInk.blocked.current
                else -> muted
            },
        )
    }
}
