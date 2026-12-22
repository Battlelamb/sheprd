package org.sheprd.remote.ui.settings

import androidx.compose.ui.graphics.Color
import org.sheprd.remote.data.MachineLinkState
import org.sheprd.remote.data.MachineState
import org.sheprd.remote.data.UserSettings
import org.sheprd.terminal.TermThemes

/** Harmonious semantic accent tints for Settings icon badges across light, dark, and monochrome dynamic themes. */
internal object SettingsAccents {
    val Computers = Color(0xFF4C8DF6)
    val Fleet = Color(0xFF7B74F7)
    val Relays = Color(0xFF1CB5A3)
    val GitHub = Color(0xFF9E6CE6)
    val Notifications = Color(0xFFEF626C)
    val Chats = Color(0xFF34B37E)
    val Voice = Color(0xFFE85D9E)
    val TerminalKeys = Color(0xFF5FA8D3)
    val Sounds = Color(0xFFF09A3E)
    val Font = Color(0xFF9E6CE6)
    val Links = Color(0xFF38A3E8)
    val Privacy = Color(0xFF5E81F4)
    val Warning = Color(0xFFF5A623)
}

/** Pure formatting & validation helpers used across Settings hub and subpages. */
internal object SettingsFormatting {
    fun computersSummary(machines: List<MachineState>): String {
        if (machines.isEmpty()) return "None paired"
        val online = machines.count { it.presentedStatus == MachineLinkState.ONLINE }
        val paired = if (machines.size == 1) "1 paired" else "${machines.size} paired"
        return if (online > 0) "$paired · $online online" else "$paired · Offline"
    }

    fun terminalSummary(settings: UserSettings): String =
        "${TermThemes.named(settings.termTheme).name} · ${settings.termFont.title}"

    fun relaysSummary(settings: UserSettings): String {
        val total = settings.relays.size
        val enabled = settings.relays.count { it.enabled }
        return when {
            total == 0 -> "None configured"
            enabled == total -> "$enabled enabled"
            else -> "$enabled of $total enabled"
        }
    }

    fun githubSummary(settings: UserSettings): String = when {
        settings.githubToken.isNotBlank() && settings.githubLogin.isNotBlank() ->
            "@${settings.githubLogin} · ${settings.githubHost}"
        settings.githubToken.isNotBlank() ->
            "Signed in · ${settings.githubHost}"
        else -> "Leased from computers"
    }

    fun notificationsSummary(settings: UserSettings): String {
        val push = if (settings.pushRelayEnabled) "Push on" else "Push off"
        return "${settings.liveStyle.title} · $push"
    }

    fun chatsSummary(settings: UserSettings): String {
        val count = settings.shortcuts.visible().size
        val shortcutsLabel = when (count) {
            0 -> "No shortcuts"
            1 -> "1 shortcut"
            else -> "$count shortcuts"
        }
        return "${settings.titleLines}L title · ${settings.detailLines}L detail · $shortcutsLabel"
    }

    fun soundsSummary(settings: UserSettings): String = when {
        settings.effectSounds && settings.haptics -> "Sounds & haptics on"
        settings.effectSounds -> "Sounds only"
        settings.haptics -> "Haptics only"
        else -> "Quiet"
    }

    fun privacySummary(settings: UserSettings): String =
        if (settings.requireBiometricLock) "Biometric lock on" else "App lock off"

    fun fontSummary(settings: UserSettings): String =
        "${settings.appFont.title} · ${settings.textSize.title}"

    fun machineStatusLabel(status: MachineLinkState): String = when (status) {
        MachineLinkState.ONLINE -> "Online"
        MachineLinkState.CONNECTING -> "Connecting"
        MachineLinkState.OFFLINE -> "Offline"
        MachineLinkState.REVOKED -> "Unpaired"
        MachineLinkState.OUTDATED -> "Update needed"
    }

    fun isValidRelayUrl(raw: String): Boolean {
        val trimmed = raw.trim()
        if (!trimmed.startsWith("https://")) return false
        val host = trimmed.removePrefix("https://").substringBefore('/').substringBefore(':')
        return host.isNotBlank() && '.' in host
    }
}
