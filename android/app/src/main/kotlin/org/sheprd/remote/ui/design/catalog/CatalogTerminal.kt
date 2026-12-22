package org.sheprd.remote.ui.design.catalog

import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import org.sheprd.model.AppAppearance
import org.sheprd.remote.ui.design.TermJoystickKey
import org.sheprd.remote.ui.design.TermPaneDots
import org.sheprd.remote.ui.design.TermSizePill
import org.sheprd.remote.ui.design.TermThemeCard
import org.sheprd.remote.ui.design.Tokens
import org.sheprd.remote.ui.design.termColor
import org.sheprd.remote.ui.terminal.ModifierKey
import org.sheprd.remote.ui.theme.SheprdColors
import org.sheprd.remote.ui.theme.SheprdTheme
import org.sheprd.terminal.TermInput
import org.sheprd.terminal.TermJoystick
import org.sheprd.terminal.TermModifierTaps
import org.sheprd.terminal.TermThemes

/** The terminal's own parts: its bars stay dark, and what lies on it reads on a dark and a light theme. */
@Composable
internal fun TerminalPartsPage() {
    CatalogSection("Modifier keys · tap, double tap to lock") {
        val taps = remember { TermModifierTaps() }
        var held by remember { mutableStateOf(TermInput.Modifiers(alt = true, ctrl = true, ctrlLocked = true)) }
        fun tap(key: TermModifierTaps.Key) {
            held = taps.tap(key, held, System.currentTimeMillis())
        }
        KeyBar {
            ModifierKey("ctrl", held.ctrl, held.ctrlLocked) { tap(TermModifierTaps.Key.CTRL) }
            ModifierKey("alt", held.alt, held.altLocked) { tap(TermModifierTaps.Key.ALT) }
            ModifierKey("shift", held.shift) { tap(TermModifierTaps.Key.SHIFT) }
        }
        CatalogCaption("ctrl is locked, alt is held for the next key")
    }
    CatalogSection("TermJoystickKey") {
        var last by remember { mutableStateOf<TermJoystick.Direction?>(null) }
        var count by remember { mutableStateOf(0) }
        KeyBar {
            TermJoystickKey(onArrow = {
                count = if (it == last) count + 1 else 1
                last = it
            })
            TermJoystick.Direction.entries.forEach { TermJoystickKey(onArrow = {}, resting = it) }
        }
        CatalogCaption(last?.let { "${it.key} × $count" } ?: "Drag the first one; the others show each direction")
    }
    CatalogSection("TermSizePill and TermPaneDots") {
        for (id in listOf("sheprd-dark", "github-light-default")) {
            val theme = TermThemes.named(id)
            Box(Modifier.fillMaxWidth().clip(RoundedCornerShape(Tokens.Radius.sm)).background(termColor(theme.background)).padding(Tokens.Space.m)) {
                TermSizePill(52, 38, 12, Modifier.align(Alignment.CenterStart))
                TermPaneDots(3, 1, termColor(theme.foreground), Modifier.align(Alignment.CenterEnd))
            }
        }
    }
    CatalogSection("TermThemeCard") {
        var chosen by remember { mutableStateOf(TermThemes.all.first().id) }
        val ids = listOf("sheprd-dark", "github-light-default", "gruvbox-dark", "catppuccin-frappe")
        ids.chunked(2).forEach { pair ->
            Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(Tokens.Space.xs)) {
                pair.forEach { id -> TermThemeCard(TermThemes.named(id), selected = id == chosen, onClick = { chosen = id }, modifier = Modifier.weight(1f)) }
            }
        }
    }
}

@Composable
private fun KeyBar(keys: @Composable () -> Unit) {
    SheprdTheme(appearance = AppAppearance.DARK) {
        Row(
            horizontalArrangement = Arrangement.spacedBy(Tokens.Space.s),
            modifier = Modifier
                .fillMaxWidth()
                .clip(RoundedCornerShape(Tokens.Radius.sm))
                .background(SheprdColors.TerminalSurface)
                .padding(Tokens.Space.m),
        ) { keys() }
    }
}
