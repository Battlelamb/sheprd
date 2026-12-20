package org.sheprd.remote.ui.deploy

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.rounded.Cancel
import androidx.compose.material.icons.rounded.CheckCircle
import androidx.compose.material.icons.rounded.RadioButtonUnchecked
import androidx.compose.material.icons.rounded.Warning
import androidx.compose.material3.Icon
import androidx.compose.material3.LinearProgressIndicator
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.text.font.FontWeight
import org.sheprd.deploy.BootstrapStep
import org.sheprd.deploy.BootstrapStepState
import org.sheprd.deploy.ServerDeployStep
import org.sheprd.remote.deploy.ServerDeployUiState
import org.sheprd.remote.ui.design.BannerCard
import org.sheprd.remote.ui.design.ButtonRole
import org.sheprd.remote.ui.design.SettingsCardItem
import org.sheprd.remote.ui.design.SettingsItemPosition
import org.sheprd.remote.ui.design.SheprdButton
import org.sheprd.remote.ui.design.Tokens
import org.sheprd.remote.ui.design.WorkingOrbit
import org.sheprd.remote.ui.design.current

/** The running deploy's steps, the server that came of it, and what went wrong. */
@Composable
internal fun DeployStatus(ui: ServerDeployUiState, actions: ServerDeployActions) {
    Column(Modifier.fillMaxWidth(), verticalArrangement = Arrangement.spacedBy(Tokens.Space.m)) {
        ui.errorMessage?.let { DeployError(it, deployFailed = ui.failure != null) }
        ui.activeStep?.let { ProgressCard(it, ui.elapsedSeconds, actions::cancelDeploy) }
        ui.completedServerName?.let { name ->
            BannerCard(
                icon = Icons.Rounded.CheckCircle,
                tone = Tokens.Status.idle.current,
                title = "$name is live",
                body = ui.completedRelayUrl?.let { "Paired over your private relay, $it." } ?: "Paired with this phone.",
            )
        }
        val batch = ui.secrets
        if (batch.ids.isNotEmpty()) {
            Text("Delivering secrets · ${batch.computer}", style = MaterialTheme.typography.titleMedium)
            batch.ids.forEach { id ->
                Text("${batch.options[id] ?: "Unavailable"} · ${batch.results[id]?.title ?: "Pending"}")
            }
            if (batch.busy) {
                LinearProgressIndicator(Modifier.fillMaxWidth())
            } else if (batch.remaining.isNotEmpty()) {
                if (!batch.online) Text("Waiting for the vault and the paired computer.")
                SheprdButton("Retry", onClick = actions::retryDelivery, enabled = batch.online, role = ButtonRole.SECONDARY)
                SheprdButton("Skip remaining secrets", onClick = actions::clearDelivery, role = ButtonRole.DESTRUCTIVE)
            } else {
                SheprdButton("Done", onClick = actions::clearDelivery, role = ButtonRole.QUIET)
            }
        }
    }
}

@Composable
internal fun DeployError(message: String, deployFailed: Boolean = false, modifier: Modifier = Modifier) {
    BannerCard(
        icon = Icons.Rounded.Warning,
        tone = Tokens.Status.blocked.current,
        title = if (deployFailed) "Deploy failed" else "That didn't work",
        body = message,
        modifier = modifier,
    )
}

@Composable
private fun ProgressCard(step: ServerDeployStep, elapsedSeconds: Int, onCancel: () -> Unit) {
    SettingsCardItem(SettingsItemPosition.SINGLE) {
        Column(
            modifier = Modifier.padding(start = Tokens.Space.xl, end = Tokens.Space.xl, top = Tokens.Space.xl, bottom = Tokens.Space.xs),
            verticalArrangement = Arrangement.spacedBy(Tokens.Space.l),
        ) {
            Row(horizontalArrangement = Arrangement.spacedBy(Tokens.Space.l)) {
                Text(step.title, style = MaterialTheme.typography.titleMedium, fontWeight = FontWeight.SemiBold, modifier = Modifier.weight(1f))
                Text(
                    "${elapsedSeconds}s",
                    style = MaterialTheme.typography.labelMedium.copy(fontFeatureSettings = "tnum"),
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                )
            }
            LinearProgressIndicator(progress = { step.progress }, modifier = Modifier.fillMaxWidth())
            val address = when (step) {
                is ServerDeployStep.BootingAndInstalling -> "${step.ip} · ${step.relayUrl}"
                is ServerDeployStep.WaitingForServer -> "${step.ip} · ${step.relayUrl}"
                else -> null
            }
            if (address != null) {
                Text(address, style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
            }
            step.bootstrapStatus?.steps?.takeIf { it.isNotEmpty() }?.let { steps ->
                Column(verticalArrangement = Arrangement.spacedBy(Tokens.Space.m)) { steps.forEach { BootstrapRow(it) } }
            }
            SheprdButton("Cancel deploy", onClick = onCancel, modifier = Modifier.align(Alignment.End), role = ButtonRole.QUIET)
        }
    }
}

@Composable
private fun BootstrapRow(step: BootstrapStep) {
    val state = step.parsedState
    val muted = MaterialTheme.colorScheme.onSurfaceVariant
    Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(Tokens.Space.m)) {
        Box(Modifier.size(Tokens.Icon.sm), contentAlignment = Alignment.Center) {
            when (state) {
                BootstrapStepState.DONE -> Icon(Icons.Rounded.CheckCircle, "Done", tint = Tokens.Status.idle.current)
                BootstrapStepState.RUNNING -> WorkingOrbit(size = Tokens.Icon.sm)
                BootstrapStepState.FAILED -> Icon(Icons.Rounded.Cancel, "Failed", tint = Tokens.Status.blocked.current)
                BootstrapStepState.PENDING, BootstrapStepState.UNKNOWN -> Icon(Icons.Rounded.RadioButtonUnchecked, "Waiting", tint = muted)
            }
        }
        Text(
            step.label,
            style = MaterialTheme.typography.bodyMedium,
            fontWeight = if (state == BootstrapStepState.RUNNING) FontWeight.SemiBold else FontWeight.Normal,
            color = when (state) {
                BootstrapStepState.RUNNING -> MaterialTheme.colorScheme.onSurface
                BootstrapStepState.FAILED -> Tokens.StatusInk.blocked.current
                else -> muted
            },
        )
    }
}
