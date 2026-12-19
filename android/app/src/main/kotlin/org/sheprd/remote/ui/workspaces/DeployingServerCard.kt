package org.sheprd.remote.ui.workspaces

import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.Close
import androidx.compose.material.icons.filled.Dns
import androidx.compose.material.icons.filled.ErrorOutline
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.LinearProgressIndicator
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import org.sheprd.deploy.ServerDeployStep
import org.sheprd.remote.deploy.ServerDeployUiState
import org.sheprd.remote.ssh.SshInstallUiState

/** What the Workspaces card says about a DigitalOcean server being deployed. */
internal data class DeployingServerRow(
    val name: String,
    val detail: String,
    val title: String,
    val subtitle: String,
    val progress: Float?,
    val elapsed: String?,
    val failed: Boolean,
) {
    companion object {
        /** The card for [ui]'s deploy, or null when Workspaces has none to show. */
        fun from(ui: ServerDeployUiState): DeployingServerRow? {
            val target = ui.target ?: return null
            val detail = "${target.region} · ${target.sizeSlug}"
            ui.activeStep?.let { step ->
                val ip = when (step) {
                    is ServerDeployStep.BootingAndInstalling -> step.ip
                    is ServerDeployStep.WaitingForServer -> step.ip
                    else -> null
                }
                return DeployingServerRow(
                    name = target.name,
                    detail = detail,
                    title = step.title,
                    subtitle = (ip?.let { "IP $it" } ?: "DigitalOcean") + " · Tap for live progress",
                    progress = step.progress,
                    elapsed = "${ui.elapsedSeconds}s",
                    failed = false,
                )
            }
            val failure = ui.failure ?: return null
            return DeployingServerRow(
                name = target.name,
                detail = detail,
                title = "Server setup failed",
                subtitle = failure,
                progress = null,
                elapsed = null,
                failed = true,
            )
        }

        /** The card for an active or failed SSH installation, or null when none. */
        fun fromSsh(ui: SshInstallUiState): DeployingServerRow? {
            val target = ui.installingTarget ?: return null
            if (ui.isInstalling) {
                return DeployingServerRow(
                    name = target,
                    detail = "SSH host",
                    title = ui.snapshot?.message ?: "Installing Sheprd over SSH…",
                    subtitle = "SSH install · Tap for live progress",
                    progress = ui.snapshot?.progress,
                    elapsed = "${ui.elapsedSeconds}s",
                    failed = false,
                )
            }
            val failure = ui.failure ?: return null
            return DeployingServerRow(
                name = target,
                detail = "SSH host",
                title = "SSH install failed",
                subtitle = failure,
                progress = null,
                elapsed = null,
                failed = true,
            )
        }
    }
}

/**
 * A server still being created, shown above the paired computers so a deploy
 * is visible in Workspaces from the first tap until the computer pairs.
 */
@Composable
internal fun DeployingServerCard(
    row: DeployingServerRow,
    onOpen: () -> Unit,
    onDismiss: () -> Unit,
    modifier: Modifier = Modifier,
) {
    val colors = MaterialTheme.colorScheme
    Column(
        modifier = modifier
            .fillMaxWidth()
            .clip(RoundedCornerShape(24.dp))
            .background(colors.surfaceContainer)
            .clickable(onClick = onOpen)
            .semantics { contentDescription = "${row.name}, ${row.title}, ${row.subtitle}" }
            .padding(start = 14.dp, end = 6.dp, top = 12.dp, bottom = 14.dp),
        verticalArrangement = Arrangement.spacedBy(6.dp),
    ) {
        Row(
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(10.dp),
        ) {
            Icon(Icons.Default.Dns, contentDescription = null, modifier = Modifier.size(20.dp))
            Column(Modifier.weight(1f)) {
                Text(
                    row.name,
                    style = MaterialTheme.typography.titleMedium,
                    fontWeight = FontWeight.SemiBold,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                )
                Text(row.detail, style = MaterialTheme.typography.labelSmall, color = colors.onSurfaceVariant)
            }
            if (row.failed) {
                Icon(Icons.Default.ErrorOutline, contentDescription = null, tint = colors.error)
                IconButton(onClick = onDismiss) {
                    Icon(Icons.Default.Close, contentDescription = "Dismiss failed server deploy")
                }
            } else {
                CircularProgressIndicator(modifier = Modifier.padding(end = 10.dp).size(16.dp), strokeWidth = 2.dp)
            }
        }
        Column(
            modifier = Modifier.padding(end = 8.dp),
            verticalArrangement = Arrangement.spacedBy(6.dp),
        ) {
            Row(verticalAlignment = Alignment.CenterVertically) {
                Text(
                    row.title,
                    style = MaterialTheme.typography.bodyMedium,
                    color = if (row.failed) colors.error else colors.onSurface,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                    modifier = Modifier.weight(1f),
                )
                row.elapsed?.let {
                    Text(it, style = MaterialTheme.typography.labelMedium, fontFamily = FontFamily.Monospace)
                }
            }
            row.progress?.let { progress ->
                LinearProgressIndicator(progress = { progress }, modifier = Modifier.fillMaxWidth())
            }
            Text(
                row.subtitle,
                style = MaterialTheme.typography.bodySmall,
                color = colors.onSurfaceVariant,
                maxLines = 2,
                overflow = TextOverflow.Ellipsis,
            )
        }
    }
}
