package org.sheprd.remote.ui.deploy

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.itemsIndexed
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.rounded.Badge
import androidx.compose.material.icons.rounded.Bolt
import androidx.compose.material.icons.rounded.Cloud
import androidx.compose.material.icons.rounded.Delete
import androidx.compose.material.icons.rounded.Dns
import androidx.compose.material.icons.rounded.Hub
import androidx.compose.material.icons.rounded.Key
import androidx.compose.material.icons.rounded.Memory
import androidx.compose.material.icons.rounded.Public
import androidx.compose.material.icons.rounded.Terminal
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import org.sheprd.deploy.CodingAgentChoice
import org.sheprd.deploy.DropletSize
import org.sheprd.deploy.DropletSummary
import org.sheprd.remote.deploy.ServerDeployUiState
import org.sheprd.remote.ui.design.ButtonRole
import org.sheprd.remote.ui.design.IconCircleButton
import org.sheprd.remote.ui.design.SectionHeader
import org.sheprd.remote.ui.design.SettingsCardItem
import org.sheprd.remote.ui.design.SettingsExpressiveGroup
import org.sheprd.remote.ui.design.SettingsIconTile
import org.sheprd.remote.ui.design.SettingsItemPosition
import org.sheprd.remote.ui.design.SettingsNavRow
import org.sheprd.remote.ui.design.SettingsSwitchRow
import org.sheprd.remote.ui.design.SheprdButton
import org.sheprd.remote.ui.design.Tokens
import org.sheprd.remote.ui.design.settingsPositionFor

/** The price DigitalOcean lists, or about what it was before its catalog loads. */
internal fun ServerDeployUiState.price(size: DropletSize): String =
    if (catalog.sizes.isEmpty()) "~${size.monthlyPrice}" else size.monthlyPrice

private fun ServerDeployUiState.sizeName(): String = selectedSize?.preset?.title ?: selectedSizeSlug

private fun ServerDeployUiState.regionName(): String =
    catalog.regions.firstOrNull { it.slug == region }?.name ?: region

/** What is being deployed or went wrong, then the choices, the servers already running, and the account. */
@Composable
internal fun DeployForm(
    ui: ServerDeployUiState,
    actions: ServerDeployActions,
    onPage: (DeployPage) -> Unit,
    modifier: Modifier = Modifier,
) {
    val list = rememberLazyListState()
    // Progress, success and errors all show at the top.
    LaunchedEffect(ui.isDeploying, ui.completedServerName, ui.errorMessage) {
        if (ui.isDeploying || ui.completedServerName != null || ui.errorMessage != null) list.animateScrollToItem(0)
    }
    LazyColumn(
        state = list,
        modifier = modifier.fillMaxWidth(),
        contentPadding = PaddingValues(start = Tokens.Space.xl, end = Tokens.Space.xl, bottom = Tokens.Space.xl),
        verticalArrangement = Arrangement.spacedBy(Tokens.Space.xxs),
    ) {
        // Always there, so the status above the choices is what the list opens on.
        item(key = "status") { DeployStatus(ui, actions) }
        if (!ui.isDeploying) {
            if (ui.secrets.ids.isEmpty()) {
                item(key = "secrets") { SectionHeader("Secrets") }
                val entries = ui.secrets.options.entries.toList()
                if (entries.isEmpty()) {
                    item(key = "no-secrets") { Text("No secrets available for any computer.", style = MaterialTheme.typography.bodyMedium) }
                }
                itemsIndexed(entries, key = { _, entry -> "secret-" + entry.key }) { index, entry ->
                    SettingsExpressiveGroup {
                        SettingsSwitchRow(
                            icon = Icons.Rounded.Key,
                            tint = MaterialTheme.colorScheme.primary,
                            title = entry.value,
                            subtitle = "env · sent after pairing",
                            checked = entry.key in ui.secrets.selected,
                            position = settingsPositionFor(index, entries.size),
                            onCheckedChange = { actions.toggleSecret(entry.key, it) },
                        )
                    }
                }
            }
            item(key = "server") { ServerRows(ui, onPage) }
            item(key = "setup") { SetupRows(ui, actions, onPage) }
        }
        val droplets = ui.catalog.droplets
        if (droplets.isNotEmpty()) {
            item(key = "running") { SectionHeader("Running servers", count = droplets.size) }
            itemsIndexed(droplets, key = { _, droplet -> droplet.id }) { index, droplet ->
                DropletRow(
                    droplet,
                    destroying = droplet.id in ui.destroyingIds,
                    position = settingsPositionFor(index, droplets.size),
                    onDestroy = { actions.destroy(droplet) },
                )
            }
        }
        if (ui.tokenSaved && !ui.isDeploying) {
            item(key = "account") { AccountRow(ui, actions) }
        }
    }
}

@Composable
private fun ServerRows(ui: ServerDeployUiState, onPage: (DeployPage) -> Unit) {
    Column {
        SectionHeader("Server")
        SettingsExpressiveGroup {
            SettingsNavRow(
                icon = Icons.Rounded.Memory,
                tint = MaterialTheme.colorScheme.primary,
                title = ui.sizeName(),
                subtitle = ui.selectedSize?.specs ?: "Not offered in ${ui.regionName()}",
                position = SettingsItemPosition.FIRST,
                onClick = { onPage(DeployPage.SIZE) },
            )
            SettingsNavRow(
                icon = Icons.Rounded.Public,
                tint = MaterialTheme.colorScheme.primary,
                title = ui.regionName(),
                subtitle = "Region ${ui.region}",
                position = SettingsItemPosition.LAST,
                onClick = { onPage(DeployPage.REGION) },
            )
        }
    }
}

@Composable
private fun SetupRows(ui: ServerDeployUiState, actions: ServerDeployActions, onPage: (DeployPage) -> Unit) {
    Column {
        SectionHeader("Setup")
        SettingsExpressiveGroup {
            SettingsNavRow(
                icon = Icons.Rounded.Badge,
                tint = MaterialTheme.colorScheme.primary,
                title = DeployPage.DETAILS.title,
                subtitle = listOf(ui.serverName, ui.customDomain).filter { it.isNotBlank() }.joinToString(" · ").ifEmpty { "Named for you" },
                position = SettingsItemPosition.FIRST,
                onClick = { onPage(DeployPage.DETAILS) },
            )
            SettingsNavRow(
                icon = Icons.Rounded.Terminal,
                tint = MaterialTheme.colorScheme.primary,
                title = DeployPage.AGENTS.title,
                subtitle = CodingAgentChoice.entries.filter { it in ui.selectedAgents }.joinToString { it.label }.ifEmpty { "None" },
                position = SettingsItemPosition.MIDDLE,
                onClick = { onPage(DeployPage.AGENTS) },
            )
            SettingsSwitchRow(
                icon = Icons.Rounded.Hub,
                tint = MaterialTheme.colorScheme.primary,
                title = "Save its relay",
                subtitle = "Adds it to your saved relays",
                checked = ui.addRelayToPhone,
                position = SettingsItemPosition.LAST,
                onCheckedChange = actions::toggleAddRelay,
            )
        }
    }
}

@Composable
private fun DropletRow(droplet: DropletSummary, destroying: Boolean, position: SettingsItemPosition, onDestroy: () -> Unit) {
    InfoRow(
        icon = Icons.Rounded.Dns,
        title = droplet.name,
        subtitle = listOfNotNull("${droplet.vcpus} vCPU · ${droplet.memoryGb} GB · ${droplet.region}", droplet.ipv4).joinToString("\n"),
        position = position,
    ) {
        if (destroying) {
            CircularProgressIndicator(Modifier.padding(Tokens.Space.l).size(Tokens.Icon.lg), strokeWidth = Tokens.Space.xxs)
        } else {
            IconCircleButton(Icons.Rounded.Delete, "Destroy ${droplet.name}", onClick = onDestroy)
        }
    }
}

@Composable
private fun AccountRow(ui: ServerDeployUiState, actions: ServerDeployActions) {
    Column {
        SectionHeader("Account")
        SettingsCardItem(SettingsItemPosition.SINGLE) {
            Column(Modifier.padding(bottom = Tokens.Space.xs)) {
                InfoContent(
                    icon = Icons.Rounded.Cloud,
                    title = "DigitalOcean",
                    subtitle = when {
                        ui.loadingCatalog -> "Loading sizes and servers…"
                        ui.signedInWithOAuth -> "Signed in"
                        else -> "API token saved, encrypted on this phone"
                    },
                )
                Row(
                    modifier = Modifier.fillMaxWidth().padding(horizontal = Tokens.Space.m),
                    horizontalArrangement = Arrangement.spacedBy(Tokens.Space.xs, Alignment.End),
                ) {
                    SheprdButton("Sign out", onClick = actions::signOut, role = ButtonRole.QUIET)
                    SheprdButton("Refresh", onClick = actions::refresh, role = ButtonRole.QUIET, enabled = !ui.loadingCatalog)
                }
            }
        }
    }
}

/** A grouped row that states something, with room for one control at its end. */
@Composable
private fun InfoRow(
    icon: ImageVector,
    title: String,
    subtitle: String,
    position: SettingsItemPosition,
    trailing: @Composable () -> Unit,
) {
    // Spaced as SettingsNavRow is, so titles line up down the form.
    SettingsCardItem(position) { InfoContent(icon, title, subtitle, trailing) }
}

@Composable
private fun InfoContent(icon: ImageVector, title: String, subtitle: String, trailing: @Composable () -> Unit = {}) {
    Row(
        modifier = Modifier.fillMaxWidth().padding(start = Tokens.Space.xl, end = Tokens.Space.m, top = Tokens.Space.l, bottom = Tokens.Space.l),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(14.dp),
    ) {
        SettingsIconTile(icon, MaterialTheme.colorScheme.primary)
        Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(Tokens.Space.xxs)) {
            Text(title, style = MaterialTheme.typography.bodyLarge, fontWeight = FontWeight.Medium)
            Text(subtitle, style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
        }
        trailing()
    }
}

/** The one thing to do next, always in reach: sign in, deploy, or open the server that is ready. */
@Composable
internal fun DeployActionBar(ui: ServerDeployUiState, actions: ServerDeployActions, onUseToken: () -> Unit) {
    if (ui.isDeploying) return
    HorizontalDivider(color = MaterialTheme.colorScheme.outlineVariant)
    Column(
        modifier = Modifier.fillMaxWidth().padding(horizontal = Tokens.Space.xl).padding(top = Tokens.Space.l, bottom = Tokens.Space.m),
        verticalArrangement = Arrangement.spacedBy(Tokens.Space.xs),
    ) {
        Row(
            modifier = Modifier.fillMaxWidth().padding(horizontal = Tokens.Space.xs).padding(bottom = Tokens.Space.xs),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(Tokens.Space.m),
        ) {
            Text(
                "Billed by DigitalOcean until you destroy it",
                style = MaterialTheme.typography.bodySmall,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
                modifier = Modifier.weight(1f),
            )
            ui.selectedSize?.let { size ->
                Text(
                    ui.price(size),
                    style = MaterialTheme.typography.titleMedium.copy(fontFeatureSettings = "tnum"),
                    fontWeight = FontWeight.SemiBold,
                )
            }
        }
        val wide = Modifier.fillMaxWidth()
        when {
            !ui.tokenSaved && ui.signingIn -> {
                SheprdButton("Signing in…", onClick = {}, modifier = wide, enabled = false)
                SheprdButton("Cancel", onClick = actions::cancelSignIn, modifier = wide, role = ButtonRole.QUIET)
            }
            !ui.tokenSaved -> {
                SheprdButton("Sign in with DigitalOcean", onClick = actions::signIn, modifier = wide)
                SheprdButton("Use an API token", onClick = onUseToken, modifier = wide, role = ButtonRole.QUIET)
            }
            ui.secrets.ids.isNotEmpty() -> {
                if (ui.completedServerName != null) {
                    SheprdButton("Open Workspaces", onClick = actions::openWorkspaces, modifier = wide)
                }
            }
            ui.completedServerName != null -> {
                SheprdButton("Open Workspaces", onClick = actions::openWorkspaces, modifier = wide)
                SheprdButton("Deploy another server", onClick = actions::deploy, modifier = wide, role = ButtonRole.QUIET)
            }
            else -> SheprdButton("Deploy server", onClick = actions::deploy, modifier = wide, icon = Icons.Rounded.Bolt)
        }
    }
}
