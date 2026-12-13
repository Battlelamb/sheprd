package org.sheprd.remote.ui.workspaces

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.material3.Card
import androidx.compose.material3.CardDefaults
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.Icon
import androidx.compose.material3.TextButton
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.ChevronRight
import androidx.compose.runtime.Composable
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.overflow.TextOverflow
import androidx.compose.ui.unit.dp
import kotlinx.coroutines.launch
import org.sheprd.model.AgentChoice
import org.sheprd.remote.data.AppRepository
import org.sheprd.remote.data.AgentStartSetting
import org.sheprd.remote.ui.design.SettingsItemPosition
import org.sheprd.remote.ui.design.SettingsSwitchRow

@Composable
internal fun AgentSettingsCard(
    agent: AgentChoice,
    repository: AppRepository,
    onSettingsChanged: () -> Unit,
) {
    val scope = rememberCoroutineScope()
    val settings by repository.settingsFlow.collectAsState(initial = null)
    if (settings == null) return
    
    val agentSettings = settings.agentSettings[agent.id] ?: AgentStartSetting()
    var modeDropdownExpanded by remember { mutableStateOf(false) }

    Card(
        modifier = Modifier.fillMaxWidth(),
        colors = CardDefaults.cardColors(
            containerColor = MaterialTheme.colorScheme.surfaceContainer,
        ),
    ) {
        Column(
            modifier = Modifier.padding(12.dp),
            verticalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            Text(
                "Agent Settings",
                style = MaterialTheme.typography.labelLarge,
                color = MaterialTheme.colorScheme.primary,
                fontWeight = FontWeight.SemiBold,
            )

            // Mode selector
            if (agent.modes.isNotEmpty()) {
                Row(
                    modifier = Modifier.fillMaxWidth(),
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.SpaceBetween,
                ) {
                    Text(
                        "Mode",
                        style = MaterialTheme.typography.labelSmall,
                        modifier = Modifier.weight(1f),
                    )
                    TextButton(
                        onClick = { modeDropdownExpanded = true },
                        modifier = Modifier.weight(1f),
                    ) {
                        Text(
                            agentSettings.mode?.let { mode ->
                                agent.modes.firstOrNull { it.id == mode }?.name ?: "Agent's default"
                            } ?: "Agent's default",
                            maxLines = 1,
                            overflow = TextOverflow.Ellipsis,
                            color = MaterialTheme.colorScheme.onSurface,
                        )
                        Icon(Icons.Default.ChevronRight, contentDescription = null)
                    }
                    DropdownMenu(
                        expanded = modeDropdownExpanded,
                        onDismissRequest = { modeDropdownExpanded = false },
                    ) {
                        DropdownMenuItem(
                            text = { Text("Agent's default") },
                            onClick = {
                                scope.launch {
                                    repository.updateSettings { current ->
                                        current.copy(
                                            agentSettings = current.agentSettings + (agent.id to agentSettings.copy(mode = null))
                                        )
                                    }
                                    onSettingsChanged()
                                }
                                modeDropdownExpanded = false
                            },
                        )
                        agent.modes.forEach { mode ->
                            DropdownMenuItem(
                                text = { Text(mode.name) },
                                onClick = {
                                    scope.launch {
                                        repository.updateSettings { current ->
                                            current.copy(
                                                agentSettings = current.agentSettings + (agent.id to agentSettings.copy(mode = mode.id))
                                            )
                                        }
                                        onSettingsChanged()
                                    }
                                    modeDropdownExpanded = false
                                },
                            )
                        }
                    }
                }
            }

            // Auto-accept toggle
            SettingsSwitchRow(
                title = "Auto-accept",
                checked = agentSettings.autoAccept,
                position = SettingsItemPosition.SINGLE,
                onCheckedChange = { enabled ->
                    scope.launch {
                        repository.updateSettings { current ->
                            current.copy(
                                agentSettings = current.agentSettings + (agent.id to agentSettings.copy(autoAccept = enabled))
                            )
                        }
                        onSettingsChanged()
                    }
                },
            )
        }
    }
}
