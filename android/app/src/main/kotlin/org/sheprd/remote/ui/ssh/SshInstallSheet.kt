package org.sheprd.remote.ui.ssh

import androidx.activity.compose.BackHandler
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.LazyRow
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.rounded.ArrowBack
import androidx.compose.material.icons.rounded.Close
import androidx.compose.material.icons.rounded.Description
import androidx.compose.material.icons.rounded.Hub
import androidx.compose.material.icons.rounded.Key
import androidx.compose.material.icons.rounded.Shield
import androidx.compose.material.icons.rounded.Terminal
import androidx.compose.material.icons.rounded.Wifi
import androidx.compose.material3.AssistChip
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.ModalBottomSheet
import androidx.compose.material3.ModalBottomSheetProperties
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Text
import androidx.compose.material3.rememberModalBottomSheetState
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import kotlinx.coroutines.launch
import org.sheprd.deploy.CodingAgentChoice
import org.sheprd.remote.ssh.DiscoveredSshHost
import org.sheprd.remote.ssh.SshAuthChoice
import org.sheprd.remote.ssh.SshInstallController
import org.sheprd.remote.ssh.SshInstallUiState
import org.sheprd.remote.ui.account.SheetSystemBars
import org.sheprd.remote.ui.design.ButtonRole
import org.sheprd.remote.ui.design.IconCircleButton
import org.sheprd.remote.ui.design.SectionHeader
import org.sheprd.remote.ui.design.SettingsExpressiveGroup
import org.sheprd.remote.ui.design.SettingsItemPosition
import org.sheprd.remote.ui.design.SettingsNavRow
import org.sheprd.remote.ui.design.SettingsSwitchRow
import org.sheprd.remote.ui.design.SheprdButton
import org.sheprd.remote.ui.design.Tokens

internal enum class SshPage(val title: String) {
    FORM("Install on SSH host"),
    AUTH("Authentication"),
    AGENTS("Coding agents"),
    KNOWN_HOSTS("Trusted host keys"),
    LOG("Install log"),
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun SshInstallSheet(
    controller: SshInstallController,
    onDismiss: () -> Unit,
    onOpenWorkspaces: () -> Unit = onDismiss,
) {
    val ui by controller.ui.collectAsState()
    val discovered by controller.discovery.hosts.collectAsState()
    var page by rememberSaveable { mutableStateOf(SshPage.FORM) }

    LaunchedEffect(Unit) { controller.loadSavedStateIfNeeded() }
    DisposableEffect(Unit) {
        controller.discovery.start()
        onDispose { controller.discovery.stop() }
    }

    val hide = if (ui.isInstalling) onOpenWorkspaces else onDismiss
    val sheet = rememberModalBottomSheetState(skipPartiallyExpanded = true)
    val scope = rememberCoroutineScope()
    fun close() {
        scope.launch { sheet.hide() }.invokeOnCompletion { hide() }
    }

    ModalBottomSheet(
        onDismissRequest = hide,
        sheetState = sheet,
        properties = ModalBottomSheetProperties(shouldDismissOnBackPress = false),
    ) {
        SheetSystemBars()
        BackHandler {
            if (page != SshPage.FORM) page = SshPage.FORM else close()
        }
        Column(modifier = Modifier.fillMaxWidth()) {
            Row(
                modifier = Modifier
                    .fillMaxWidth()
                    .padding(horizontal = Tokens.Space.xl, vertical = Tokens.Space.s),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(Tokens.Space.m),
            ) {
                if (page != SshPage.FORM) {
                    IconCircleButton(
                        icon = Icons.AutoMirrored.Rounded.ArrowBack,
                        contentDescription = "Back",
                        onClick = { page = SshPage.FORM },
                    )
                }
                Text(
                    page.title,
                    style = MaterialTheme.typography.titleLarge,
                    fontWeight = FontWeight.Bold,
                    modifier = Modifier.weight(1f).semantics { heading() },
                )
                IconCircleButton(
                    icon = Icons.Rounded.Close,
                    contentDescription = if (ui.isInstalling) "Hide" else "Close",
                    onClick = ::close,
                )
            }

            when (page) {
                SshPage.FORM -> SshInstallForm(
                    ui = ui,
                    discovered = discovered,
                    controller = controller,
                    onPage = { page = it },
                    onOpenWorkspaces = onOpenWorkspaces,
                )
                SshPage.AUTH -> SshAuthPage(ui, controller)
                SshPage.AGENTS -> SshAgentsPage(ui, controller)
                SshPage.KNOWN_HOSTS -> SshKnownHostsPage(ui, controller)
                SshPage.LOG -> SshInstallLogPage(ui.snapshot?.logTail.orEmpty())
            }
        }
    }
}

@Composable
private fun SshInstallForm(
    ui: SshInstallUiState,
    discovered: List<DiscoveredSshHost>,
    controller: SshInstallController,
    onPage: (SshPage) -> Unit,
    onOpenWorkspaces: () -> Unit,
) {
    val list = rememberLazyListState()
    LaunchedEffect(ui.isInstalling, ui.pendingTrust != null, ui.hostKeyMismatch != null, ui.completedComputerName, ui.errorMessage) {
        if (ui.isInstalling || ui.pendingTrust != null || ui.hostKeyMismatch != null ||
            ui.completedComputerName != null || ui.errorMessage != null
        ) {
            list.animateScrollToItem(0)
        }
    }

    Column(modifier = Modifier.fillMaxWidth().imePadding()) {
        LazyColumn(
            state = list,
            modifier = Modifier.fillMaxWidth().weight(1f, fill = false),
            contentPadding = PaddingValues(horizontal = Tokens.Space.xl, vertical = Tokens.Space.m),
            verticalArrangement = Arrangement.spacedBy(Tokens.Space.m),
        ) {
            item(key = "intro") {
                Text(
                    "Install Sheprd on any Linux or macOS host over SSH with no root required, then auto-pair this phone.",
                    style = MaterialTheme.typography.bodySmall,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                )
            }

            item(key = "status") {
                SshInstallStatus(
                    ui = ui,
                    onTrustHostKey = controller::trustPendingHostKey,
                    onReplaceHostKey = controller::replaceChangedHostKey,
                    onDismissTrust = controller::dismissTrustPrompt,
                    onOpenLog = { onPage(SshPage.LOG) },
                    onCancel = controller::cancelInstall,
                )
            }

            if (!ui.isInstalling) {
                item(key = "target") {
                    Column(verticalArrangement = Arrangement.spacedBy(Tokens.Space.s)) {
                        SectionHeader("SSH Host")
                        OutlinedTextField(
                            value = ui.targetText,
                            onValueChange = controller::updateTarget,
                            label = { Text("user@host or user@host:2222") },
                            singleLine = true,
                            modifier = Modifier.fillMaxWidth(),
                        )
                        if (discovered.isNotEmpty()) {
                            LazyRow(horizontalArrangement = Arrangement.spacedBy(Tokens.Space.s)) {
                                items(discovered, key = { it.id }) { host ->
                                    AssistChip(
                                        onClick = { controller.applyDiscoveredHost(host) },
                                        label = { Text(host.name) },
                                        leadingIcon = { Icon(Icons.Rounded.Wifi, contentDescription = null) },
                                    )
                                }
                            }
                        }
                        if (ui.recentHosts.isNotEmpty()) {
                            LazyRow(horizontalArrangement = Arrangement.spacedBy(Tokens.Space.s)) {
                                items(ui.recentHosts, key = { it }) { recent ->
                                    AssistChip(
                                        onClick = { controller.updateTarget(recent) },
                                        label = { Text(recent, fontFamily = FontFamily.Monospace) },
                                    )
                                }
                            }
                        }
                    }
                }

                item(key = "setup") {
                    Column {
                        SectionHeader("Credentials & Setup")
                        val hasKnown = ui.knownHosts.isNotEmpty()
                        val hasLog = ui.snapshot?.logTail?.isNotEmpty() == true
                        SettingsExpressiveGroup {
                            SettingsNavRow(
                                icon = Icons.Rounded.Key,
                                tint = MaterialTheme.colorScheme.primary,
                                title = "Authentication",
                                subtitle = authSummary(ui),
                                position = SettingsItemPosition.FIRST,
                                onClick = { onPage(SshPage.AUTH) },
                            )
                            SettingsSwitchRow(
                                icon = Icons.Rounded.Hub,
                                tint = MaterialTheme.colorScheme.primary,
                                title = "Reach over relays",
                                subtitle = "Connect from any network, not just LAN",
                                checked = ui.enableRelays,
                                onCheckedChange = controller::toggleRelays,
                                position = SettingsItemPosition.MIDDLE,
                            )
                            SettingsNavRow(
                                icon = Icons.Rounded.Terminal,
                                tint = MaterialTheme.colorScheme.primary,
                                title = "Coding agents",
                                subtitle = agentsSummary(ui),
                                position = if (!hasKnown && !hasLog) SettingsItemPosition.LAST else SettingsItemPosition.MIDDLE,
                                onClick = { onPage(SshPage.AGENTS) },
                            )
                            if (hasKnown) {
                                SettingsNavRow(
                                    icon = Icons.Rounded.Shield,
                                    tint = MaterialTheme.colorScheme.primary,
                                    title = "Trusted host keys",
                                    subtitle = "${ui.knownHosts.size} pinned",
                                    position = if (!hasLog) SettingsItemPosition.LAST else SettingsItemPosition.MIDDLE,
                                    onClick = { onPage(SshPage.KNOWN_HOSTS) },
                                )
                            }
                            if (hasLog) {
                                SettingsNavRow(
                                    icon = Icons.Rounded.Description,
                                    tint = MaterialTheme.colorScheme.primary,
                                    title = "Last install log",
                                    subtitle = "${ui.snapshot?.logTail?.size ?: 0} lines",
                                    position = SettingsItemPosition.LAST,
                                    onClick = { onPage(SshPage.LOG) },
                                )
                            }
                        }
                    }
                }
            }
        }

        if (!ui.isInstalling && ui.pendingTrust == null && ui.hostKeyMismatch == null) {
            Column(
                modifier = Modifier
                    .fillMaxWidth()
                    .padding(horizontal = Tokens.Space.xl, vertical = Tokens.Space.m),
                verticalArrangement = Arrangement.spacedBy(Tokens.Space.xs),
            ) {
                if (ui.completedComputerName != null) {
                    SheprdButton(
                        "Open Workspaces",
                        onClick = onOpenWorkspaces,
                        role = ButtonRole.PROMINENT,
                        modifier = Modifier.fillMaxWidth(),
                    )
                    SheprdButton(
                        "Install on Another Host",
                        onClick = controller::startAnother,
                        role = ButtonRole.QUIET,
                        modifier = Modifier.fillMaxWidth(),
                    )
                } else {
                    SheprdButton(
                        "Install & Pair",
                        onClick = controller::beginInstall,
                        enabled = ui.canStart,
                        role = ButtonRole.PROMINENT,
                        modifier = Modifier.fillMaxWidth(),
                    )
                }
            }
        }
    }
}

private fun authSummary(ui: SshInstallUiState): String = when (ui.authChoice) {
    SshAuthChoice.PRIVATE_KEY -> when {
        ui.pastedPrivateKey.isNotBlank() -> "Pasted SSH key"
        ui.savedKeyMeta != null -> "Keystore ${ui.savedKeyMeta.algorithm}"
        else -> "Tap to generate or import key"
    }
    SshAuthChoice.PASSWORD -> if (ui.password.isEmpty()) "Password (not entered)" else "Password (in memory)"
}

private fun agentsSummary(ui: SshInstallUiState): String {
    val picked = CodingAgentChoice.entries.filter { it in ui.selectedAgents }.map { it.label }
    return if (picked.isEmpty()) "Keep existing only" else picked.joinToString(", ")
}
