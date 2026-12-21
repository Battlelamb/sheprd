package org.sheprd.remote.ui.settings

import androidx.compose.foundation.background
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.rounded.Check
import androidx.compose.material.icons.rounded.RestartAlt
import androidx.compose.material3.FilterChip
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.unit.dp
import org.sheprd.remote.data.UserSettings
import org.sheprd.remote.ui.design.SettingsCardItem
import org.sheprd.remote.ui.design.SettingsItemPosition
import org.sheprd.remote.ui.design.SettingsSectionHeader
import org.sheprd.remote.ui.theme.SheprdColors
import org.sheprd.terminal.TermKeysLayout

/**
 * Settings for the terminal's two key rows (iOS `TerminalKeysView`): a
 * preview of both rows, then the keys each row offers. Adding a key to one
 * row takes it out of the other; the keyboard key always stays in a row.
 */
@Composable
internal fun TerminalKeysSettingsPage(
    settings: UserSettings,
    onUpdate: ((UserSettings) -> UserSettings) -> Unit,
) {
    val layout = settings.termKeys
    LazyColumn(
        modifier = Modifier.fillMaxSize(),
        contentPadding = PaddingValues(horizontal = 16.dp, vertical = 8.dp),
        verticalArrangement = Arrangement.spacedBy(2.dp),
    ) {
        item(key = "preview") {
            SettingsSectionHeader(title = "Key Rows Preview")
            Surface(
                modifier = Modifier.fillMaxWidth(),
                shape = RoundedCornerShape(22.dp),
                color = SheprdColors.TerminalBackground,
            ) {
                Column(Modifier.fillMaxWidth().padding(14.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
                    // ctrl, alt, and shift always start the top row.
                    PreviewRow(listOf("ctrl", "alt", "shift"), layout.top.map { it.label })
                    PreviewRow(emptyList(), layout.bottom.map { it.label })
                }
            }
        }
        for (row in TermKeysLayout.Row.entries) {
            item(key = "row-$row") {
                KeyPicker(row, layout) { choice -> onUpdate { it.copy(termKeys = it.termKeys.toggled(choice, row)) } }
            }
        }
        item(key = "reset") {
            Spacer(Modifier.height(14.dp))
            OutlinedButton(
                enabled = !layout.isDefault,
                onClick = { onUpdate { it.copy(termKeys = TermKeysLayout()) } },
                modifier = Modifier.fillMaxWidth(),
                shape = RoundedCornerShape(14.dp),
            ) {
                Icon(Icons.Rounded.RestartAlt, contentDescription = null, modifier = Modifier.size(18.dp))
                Spacer(Modifier.width(8.dp))
                Text("Restore Default Keys")
            }
            Spacer(Modifier.height(24.dp))
        }
    }
}

@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun KeyPicker(row: TermKeysLayout.Row, layout: TermKeysLayout, onToggle: (TermKeysLayout.Choice) -> Unit) {
    val keys = layout.row(row)
    SettingsSectionHeader(
        title = if (row == TermKeysLayout.Row.TOP) "Top Row" else "Bottom Row",
        trailing = "${keys.size} keys",
    )
    SettingsCardItem(position = SettingsItemPosition.SINGLE) {
        Column(Modifier.fillMaxWidth().padding(16.dp), verticalArrangement = Arrangement.spacedBy(12.dp)) {
            Text(
                text = if (row == TermKeysLayout.Row.TOP) {
                    "Tap a key to add it to the end of the top row, or to take it out. ctrl, alt, and shift always start this row."
                } else {
                    "Tap a key to add it to the end of the bottom row, or to take it out. A key sits in one row at a time."
                },
                style = MaterialTheme.typography.bodySmall,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
            )
            FlowRow(horizontalArrangement = Arrangement.spacedBy(8.dp), verticalArrangement = Arrangement.spacedBy(4.dp)) {
                TermKeysLayout.choices.forEach { choice ->
                    val selected = keys.any { it.key == choice.key }
                    FilterChip(
                        selected = selected,
                        enabled = !(selected && !layout.canRemove(choice.key)),
                        onClick = { onToggle(choice) },
                        leadingIcon = if (selected) {
                            { Icon(Icons.Rounded.Check, contentDescription = null, modifier = Modifier.size(16.dp)) }
                        } else {
                            null
                        },
                        label = { Text(choice.label, fontFamily = FontFamily.Monospace) },
                        modifier = Modifier.semantics { contentDescription = choice.name },
                    )
                }
            }
        }
    }
}

@Composable
private fun PreviewRow(modifiers: List<String>, labels: List<String>) {
    Row(
        modifier = Modifier.fillMaxWidth().horizontalScroll(rememberScrollState()),
        horizontalArrangement = Arrangement.spacedBy(6.dp),
    ) {
        modifiers.forEach { PreviewKey(it, modifier = true) }
        labels.forEach { PreviewKey(it, modifier = false) }
    }
}

@Composable
private fun PreviewKey(label: String, modifier: Boolean) {
    Box(
        modifier = Modifier
            .clip(RoundedCornerShape(8.dp))
            .background(SheprdColors.TerminalSurface)
            .padding(horizontal = 10.dp, vertical = 6.dp),
    ) {
        Text(
            text = label,
            style = MaterialTheme.typography.labelMedium,
            fontFamily = FontFamily.Monospace,
            color = if (modifier) SheprdColors.StatusWorking else SheprdColors.TerminalForeground,
        )
    }
}
