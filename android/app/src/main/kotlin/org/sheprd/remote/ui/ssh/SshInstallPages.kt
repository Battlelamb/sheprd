package org.sheprd.remote.ui.ssh

import android.content.ClipData
import android.content.ClipboardManager
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.lazy.itemsIndexed
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.rounded.Check
import androidx.compose.material.icons.rounded.ContentCopy
import androidx.compose.material.icons.rounded.DeleteOutline
import androidx.compose.material.icons.rounded.FolderOpen
import androidx.compose.material.icons.rounded.Key
import androidx.compose.material.icons.rounded.Terminal
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.SegmentedButton
import androidx.compose.material3.SegmentedButtonDefaults
import androidx.compose.material3.SingleChoiceSegmentedButtonRow
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.input.PasswordVisualTransformation
import org.sheprd.deploy.CodingAgentChoice
import org.sheprd.remote.ssh.SshAuthChoice
import org.sheprd.remote.ssh.SshInstallController
import org.sheprd.remote.ssh.SshInstallUiState
import org.sheprd.remote.ui.design.AgentIcon
import org.sheprd.remote.ui.design.AgentIconSize
import org.sheprd.remote.ui.design.ButtonRole
import org.sheprd.remote.ui.design.SectionHeader
import org.sheprd.remote.ui.design.SettingsCardItem
import org.sheprd.remote.ui.design.SettingsItemPosition
import org.sheprd.remote.ui.design.SheprdButton
import org.sheprd.remote.ui.design.Tokens
import org.sheprd.remote.ui.design.settingsPositionFor

@Composable
internal fun SshAuthPage(
    ui: SshInstallUiState,
    controller: SshInstallController,
    modifier: Modifier = Modifier,
) {
    val context = LocalContext.current
    var copied by remember { mutableStateOf(false) }

    val filePicker = rememberLauncherForActivityResult(ActivityResultContracts.OpenDocument()) { uri ->
        if (uri == null) return@rememberLauncherForActivityResult
        runCatching {
            context.contentResolver.openInputStream(uri)?.bufferedReader()?.use { it.readText() }
        }.getOrNull()?.let { text ->
            controller.updatePastedPrivateKey(text)
            controller.saveImportedKey(text, ui.keyPassphrase)
        }
    }

    LazyColumn(
        modifier = modifier.fillMaxWidth().imePadding(),
        contentPadding = PaddingValues(horizontal = Tokens.Space.xl, vertical = Tokens.Space.m),
        verticalArrangement = Arrangement.spacedBy(Tokens.Space.l),
    ) {
        item(key = "method") {
            SingleChoiceSegmentedButtonRow(modifier = Modifier.fillMaxWidth()) {
                SshAuthChoice.entries.forEachIndexed { idx, choice ->
                    SegmentedButton(
                        selected = ui.authChoice == choice,
                        onClick = { controller.updateAuthChoice(choice) },
                        shape = SegmentedButtonDefaults.itemShape(idx, SshAuthChoice.entries.size),
                    ) { Text(choice.label) }
                }
            }
        }

        when (ui.authChoice) {
            SshAuthChoice.PRIVATE_KEY -> {
                item(key = "saved-key") {
                    val meta = ui.savedKeyMeta
                    if (meta != null) {
                        SettingsCardItem(SettingsItemPosition.SINGLE) {
                            Column(
                                modifier = Modifier.padding(Tokens.Space.xl),
                                verticalArrangement = Arrangement.spacedBy(Tokens.Space.m),
                            ) {
                                Row(
                                    verticalAlignment = Alignment.CenterVertically,
                                    horizontalArrangement = Arrangement.spacedBy(Tokens.Space.s),
                                ) {
                                    Icon(Icons.Rounded.Key, contentDescription = null, tint = MaterialTheme.colorScheme.primary)
                                    Text(
                                        "Saved Keystore key (${meta.algorithm})",
                                        style = MaterialTheme.typography.titleSmall,
                                        fontWeight = FontWeight.SemiBold,
                                    )
                                }
                                Text(
                                    meta.fingerprintSha256,
                                    style = MaterialTheme.typography.labelSmall,
                                    fontFamily = FontFamily.Monospace,
                                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                                )
                                Row(horizontalArrangement = Arrangement.spacedBy(Tokens.Space.s)) {
                                    SheprdButton(
                                        if (copied) "Copied public key" else "Copy public key",
                                        onClick = {
                                            copyToClipboard(context, "SSH public key", meta.publicKeyOpenssh)
                                            copied = true
                                        },
                                        role = ButtonRole.SECONDARY,
                                        modifier = Modifier.weight(1f),
                                    )
                                    SheprdButton(
                                        "Copy setup cmd",
                                        onClick = {
                                            val cmd = "mkdir -p ~/.ssh && chmod 700 ~/.ssh && echo '${meta.publicKeyOpenssh}' >> ~/.ssh/authorized_keys && chmod 600 ~/.ssh/authorized_keys"
                                            copyToClipboard(context, "authorized_keys command", cmd)
                                        },
                                        role = ButtonRole.QUIET,
                                    )
                                }
                                SheprdButton(
                                    "Remove saved key",
                                    onClick = {
                                        controller.forgetSavedKey()
                                        copied = false
                                    },
                                    role = ButtonRole.DESTRUCTIVE,
                                )
                            }
                        }
                    } else {
                        SettingsCardItem(SettingsItemPosition.SINGLE) {
                            Column(
                                modifier = Modifier.padding(Tokens.Space.xl),
                                verticalArrangement = Arrangement.spacedBy(Tokens.Space.m),
                            ) {
                                Text("Generate an Ed25519 key", style = MaterialTheme.typography.titleSmall, fontWeight = FontWeight.SemiBold)
                                Text(
                                    "Creates an Ed25519 keypair encrypted with Android Keystore so you can reuse it across hosts.",
                                    style = MaterialTheme.typography.bodySmall,
                                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                                )
                                SheprdButton(
                                    "Generate Ed25519 Key",
                                    onClick = { controller.generateSavedKey() },
                                    role = ButtonRole.PROMINENT,
                                    modifier = Modifier.fillMaxWidth(),
                                )
                            }
                        }
                    }
                }

                item(key = "import-paste") {
                    SettingsCardItem(SettingsItemPosition.SINGLE) {
                        Column(
                            modifier = Modifier.padding(Tokens.Space.xl),
                            verticalArrangement = Arrangement.spacedBy(Tokens.Space.m),
                        ) {
                            Text("Import or paste private key", style = MaterialTheme.typography.titleSmall, fontWeight = FontWeight.SemiBold)
                            SheprdButton(
                                "Import key file",
                                onClick = { filePicker.launch(arrayOf("*/*")) },
                                role = ButtonRole.SECONDARY,
                                modifier = Modifier.fillMaxWidth(),
                            )
                            OutlinedTextField(
                                value = ui.pastedPrivateKey,
                                onValueChange = controller::updatePastedPrivateKey,
                                label = { Text("OpenSSH / PEM private key") },
                                modifier = Modifier.fillMaxWidth(),
                                minLines = 3,
                                maxLines = 6,
                            )
                            OutlinedTextField(
                                value = ui.keyPassphrase,
                                onValueChange = controller::updateKeyPassphrase,
                                label = { Text("Key passphrase (optional)") },
                                visualTransformation = PasswordVisualTransformation(),
                                singleLine = true,
                                modifier = Modifier.fillMaxWidth(),
                            )
                            if (ui.pastedPrivateKey.isNotBlank()) {
                                SheprdButton(
                                    "Save key to Keystore",
                                    onClick = { controller.saveImportedKey(ui.pastedPrivateKey, ui.keyPassphrase) },
                                    role = ButtonRole.PROMINENT,
                                    modifier = Modifier.fillMaxWidth(),
                                )
                            }
                        }
                    }
                }
            }

            SshAuthChoice.PASSWORD -> {
                item(key = "password") {
                    SettingsCardItem(SettingsItemPosition.SINGLE) {
                        Column(
                            modifier = Modifier.padding(Tokens.Space.xl),
                            verticalArrangement = Arrangement.spacedBy(Tokens.Space.m),
                        ) {
                            OutlinedTextField(
                                value = ui.password,
                                onValueChange = controller::updatePassword,
                                label = { Text("SSH password") },
                                visualTransformation = PasswordVisualTransformation(),
                                singleLine = true,
                                modifier = Modifier.fillMaxWidth(),
                            )
                            Text(
                                "Kept strictly in memory for this connection and never written to disk.",
                                style = MaterialTheme.typography.bodySmall,
                                color = MaterialTheme.colorScheme.onSurfaceVariant,
                            )
                        }
                    }
                }
            }
        }
    }
}

@Composable
internal fun SshAgentsPage(
    ui: SshInstallUiState,
    controller: SshInstallController,
    modifier: Modifier = Modifier,
) {
    val all = CodingAgentChoice.entries
    LazyColumn(
        modifier = modifier.fillMaxWidth(),
        contentPadding = PaddingValues(horizontal = Tokens.Space.xl, vertical = Tokens.Space.m),
        verticalArrangement = Arrangement.spacedBy(Tokens.Space.xxs),
    ) {
        item(key = "hint") {
            Text(
                "Optional coding agents to install on the host. Agents already installed are left untouched.",
                style = MaterialTheme.typography.bodySmall,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
                modifier = Modifier.padding(bottom = Tokens.Space.m),
            )
        }
        itemsIndexed(all, key = { _, a -> a.key }) { index, agent ->
            val selected = agent in ui.selectedAgents
            SettingsCardItem(
                position = settingsPositionFor(index, all.size),
                onClick = { controller.toggleAgent(agent) },
            ) {
                Row(
                    modifier = Modifier.fillMaxWidth().padding(horizontal = Tokens.Space.xl, vertical = Tokens.Space.l),
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(Tokens.Space.l),
                ) {
                    AgentIcon(agent = agent.key, size = AgentIconSize.MEDIUM)
                    Text(
                        agent.label,
                        style = MaterialTheme.typography.bodyLarge,
                        fontWeight = FontWeight.Medium,
                        modifier = Modifier.weight(1f),
                    )
                    if (selected) {
                        Icon(Icons.Rounded.Check, contentDescription = "Selected", tint = MaterialTheme.colorScheme.primary)
                    }
                }
            }
        }
    }
}

@Composable
internal fun SshKnownHostsPage(
    ui: SshInstallUiState,
    controller: SshInstallController,
    modifier: Modifier = Modifier,
) {
    val entries = ui.knownHosts.entries.sortedBy { it.key }
    LazyColumn(
        modifier = modifier.fillMaxWidth(),
        contentPadding = PaddingValues(horizontal = Tokens.Space.xl, vertical = Tokens.Space.m),
        verticalArrangement = Arrangement.spacedBy(Tokens.Space.xxs),
    ) {
        if (entries.isEmpty()) {
            item(key = "empty") {
                Text(
                    "Host keys are pinned automatically after you verify them on first connection.",
                    style = MaterialTheme.typography.bodyMedium,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                )
            }
        } else {
            itemsIndexed(entries, key = { _, e -> e.key }) { index, (hostId, info) ->
                SettingsCardItem(position = settingsPositionFor(index, entries.size)) {
                    Row(
                        modifier = Modifier.fillMaxWidth().padding(horizontal = Tokens.Space.xl, vertical = Tokens.Space.m),
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.spacedBy(Tokens.Space.m),
                    ) {
                        Column(Modifier.weight(1f)) {
                            Text(hostId, style = MaterialTheme.typography.bodyLarge, fontWeight = FontWeight.Medium)
                            Text(
                                "${info.algorithm} · ${info.fingerprintSha256}",
                                style = MaterialTheme.typography.labelSmall,
                                fontFamily = FontFamily.Monospace,
                                color = MaterialTheme.colorScheme.onSurfaceVariant,
                            )
                        }
                        IconButton(onClick = { controller.forgetHostKey(hostId) }) {
                            Icon(Icons.Rounded.DeleteOutline, contentDescription = "Forget $hostId")
                        }
                    }
                }
            }
        }
    }
}

@Composable
internal fun SshInstallLogPage(
    lines: List<String>,
    modifier: Modifier = Modifier,
) {
    val context = LocalContext.current
    Column(modifier = modifier.fillMaxWidth()) {
        Row(
            modifier = Modifier.fillMaxWidth().padding(horizontal = Tokens.Space.xl),
            horizontalArrangement = Arrangement.End,
        ) {
            SheprdButton(
                "Copy log",
                onClick = { copyToClipboard(context, "SSH install log", lines.joinToString("\n")) },
                role = ButtonRole.QUIET,
            )
        }
        LazyColumn(
            modifier = Modifier.fillMaxWidth().weight(1f),
            contentPadding = PaddingValues(horizontal = Tokens.Space.xl, vertical = Tokens.Space.m),
            verticalArrangement = Arrangement.spacedBy(Tokens.Space.xxs),
        ) {
            items(lines) { line ->
                Text(line, style = MaterialTheme.typography.labelSmall, fontFamily = FontFamily.Monospace)
            }
        }
    }
}

private fun copyToClipboard(context: android.content.Context, label: String, text: String) {
    val clipboard = context.getSystemService(ClipboardManager::class.java)
    clipboard?.setPrimaryClip(ClipData.newPlainText(label, text))
}
