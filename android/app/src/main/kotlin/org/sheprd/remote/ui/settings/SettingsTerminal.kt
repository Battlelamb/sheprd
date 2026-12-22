package org.sheprd.remote.ui.settings

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.rounded.Check
import androidx.compose.material.icons.rounded.TextFields
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.Icon
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.semantics.selected
import androidx.compose.ui.semantics.semantics
import org.sheprd.model.AppFont
import org.sheprd.remote.data.UserSettings
import org.sheprd.remote.ui.design.SettingsFootnote
import org.sheprd.remote.ui.design.SettingsItemPosition
import org.sheprd.remote.ui.design.SettingsNavRow
import org.sheprd.remote.ui.design.SettingsSectionHeader
import org.sheprd.remote.ui.design.TermThemeCard
import org.sheprd.remote.ui.design.Tokens
import org.sheprd.remote.ui.theme.resolveFontFamily
import org.sheprd.terminal.TermThemes

/** Settings for how terminals look: a card for each theme, two to a row, then the font. Both apply at once to open terminals. */
@Composable
internal fun TerminalSettingsPage(
    settings: UserSettings,
    onUpdate: ((UserSettings) -> UserSettings) -> Unit,
) {
    val chosen = TermThemes.named(settings.termTheme)
    val family = resolveFontFamily(settings.termFont)
    LazyColumn(
        modifier = Modifier.fillMaxSize(),
        contentPadding = PaddingValues(horizontal = Tokens.Space.xl, vertical = Tokens.Space.m),
        verticalArrangement = Arrangement.spacedBy(Tokens.Space.xs),
    ) {
        item(key = "theme") { SettingsSectionHeader(title = "Theme", trailing = chosen.name) }
        items(TermThemes.all.chunked(2), key = { it.first().id }, contentType = { "themes" }) { pair ->
            Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(Tokens.Space.xs)) {
                pair.forEach { theme ->
                    TermThemeCard(
                        theme = theme,
                        selected = theme == chosen,
                        onClick = { onUpdate { it.copy(termTheme = theme.id) } },
                        font = family,
                        modifier = Modifier.weight(1f),
                    )
                }
                if (pair.size == 1) Spacer(Modifier.weight(1f))
            }
        }
        item(key = "font") {
            SettingsSectionHeader(title = "Font")
            FontRow(settings.termFont) { font -> onUpdate { it.copy(termFont = font) } }
            SettingsFootnote("Used in light and dark appearance. Colors a program chooses itself stay as they are. Pinch a terminal to change its text size.")
            Spacer(Modifier.height(Tokens.Space.xxxl))
        }
    }
}

@Composable
private fun FontRow(selected: AppFont, onSelect: (AppFont) -> Unit) {
    var open by remember { mutableStateOf(false) }
    Box(Modifier.fillMaxWidth(), contentAlignment = Alignment.BottomEnd) {
        SettingsNavRow(
            icon = Icons.Rounded.TextFields,
            tint = SettingsAccents.Font,
            title = "Font",
            subtitle = selected.title,
            position = SettingsItemPosition.SINGLE,
            onClick = { open = true },
        )
        Box {
            DropdownMenu(expanded = open, onDismissRequest = { open = false }) {
                AppFont.entries.filter { it.isMonospace }.forEach { font ->
                    DropdownMenuItem(
                        text = { Text(font.title, fontFamily = resolveFontFamily(font)) },
                        trailingIcon = if (font == selected) ({ Icon(Icons.Rounded.Check, contentDescription = null) }) else null,
                        onClick = {
                            open = false
                            onSelect(font)
                        },
                        modifier = Modifier.semantics { this.selected = font == selected },
                    )
                }
            }
        }
    }
}
