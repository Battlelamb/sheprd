package org.sheprd.remote.ui.settings

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test
import org.sheprd.model.AppFont
import org.sheprd.model.AppTextSize
import org.sheprd.model.Computer
import org.sheprd.model.Fingerprint
import org.sheprd.model.TextShortcut
import org.sheprd.model.TextShortcuts
import org.sheprd.relay.SavedRelay
import org.sheprd.remote.data.MachineLinkState
import org.sheprd.remote.data.MachineState
import org.sheprd.remote.data.AppRepository
import org.sheprd.remote.data.UserSettings
import org.sheprd.remote.ui.design.SettingsItemPosition
import org.sheprd.remote.ui.design.settingsPositionFor

class SettingsFormattingTest {
    private fun fakeMachine(id: String, status: MachineLinkState): MachineState =
        MachineState(
            computer = Computer(
                device = id,
                name = "Host $id",
                origins = listOf("https://192.168.1.10:7443"),
                fingerprint = Fingerprint("abcdef0123456789"),
            ),
            status = status,
        )

    @Test
    fun positionForMapsSingleFirstMiddleLast() {
        assertEquals(SettingsItemPosition.SINGLE, settingsPositionFor(0, 1))
        assertEquals(SettingsItemPosition.FIRST, settingsPositionFor(0, 3))
        assertEquals(SettingsItemPosition.MIDDLE, settingsPositionFor(1, 3))
        assertEquals(SettingsItemPosition.LAST, settingsPositionFor(2, 3))
    }

    @Test
    fun computersSummaryReflectsOnlineAndOfflineCounts() {
        assertEquals("None paired", SettingsFormatting.computersSummary(emptyList()))
        assertEquals(
            "1 paired · 1 online",
            SettingsFormatting.computersSummary(listOf(fakeMachine("a", MachineLinkState.ONLINE))),
        )
        assertEquals(
            "2 paired · Offline",
            SettingsFormatting.computersSummary(
                listOf(
                    fakeMachine("a", MachineLinkState.OFFLINE),
                    fakeMachine("b", MachineLinkState.CONNECTING),
                ),
            ),
        )
        assertEquals(
            "2 paired · 1 online",
            SettingsFormatting.computersSummary(
                listOf(
                    fakeMachine("a", MachineLinkState.ONLINE),
                    fakeMachine("b", MachineLinkState.OFFLINE),
                ),
            ),
        )
    }

    @Test
    fun relaysAndGitHubSummariesAreConcise() {
        val defaultSettings = UserSettings()
        assertEquals("2 enabled", SettingsFormatting.relaysSummary(defaultSettings))
        assertEquals(
            "1 of 2 enabled",
            SettingsFormatting.relaysSummary(
                defaultSettings.copy(
                    relays = listOf(
                        SavedRelay("https://a.example.com", enabled = true),
                        SavedRelay("https://b.example.com", enabled = false),
                    ),
                ),
            ),
        )
        assertEquals("Leased from computers", SettingsFormatting.githubSummary(defaultSettings))
        assertEquals(
            "Signed in · github.com",
            SettingsFormatting.githubSummary(defaultSettings.copy(githubToken = "ghp_123")),
        )
        assertEquals(
            "@octocat · github.example.com",
            SettingsFormatting.githubSummary(
                defaultSettings.copy(
                    githubToken = "ghp_123",
                    githubLogin = "octocat",
                    githubHost = "github.example.com",
                ),
            ),
        )
    }

    @Test
    fun chatsSoundsAndPrivacySummariesFormatCleanly() {
        val base = UserSettings()
        assertEquals(
            "2L title · 2L detail · ${TextShortcut.DEFAULTS.size} shortcuts",
            SettingsFormatting.chatsSummary(base),
        )
        assertEquals(
            "2L title · 2L detail · No shortcuts",
            SettingsFormatting.chatsSummary(base.copy(shortcuts = TextShortcuts())),
        )
        assertEquals(
            "1L title · 3L detail · 1 shortcut",
            SettingsFormatting.chatsSummary(
                base.copy(
                    titleLines = 1,
                    detailLines = 3,
                    shortcuts = TextShortcuts(listOf(TextShortcut("1", ";t", "test"))),
                ),
            ),
        )
        assertEquals("Sounds & haptics on", SettingsFormatting.soundsSummary(base))
        assertEquals("Sounds only", SettingsFormatting.soundsSummary(base.copy(haptics = false)))
        assertEquals("Haptics only", SettingsFormatting.soundsSummary(base.copy(effectSounds = false)))
        assertEquals("Quiet", SettingsFormatting.soundsSummary(base.copy(effectSounds = false, haptics = false)))
        assertEquals("App lock off", SettingsFormatting.privacySummary(base))
        assertEquals("Biometric lock on", SettingsFormatting.privacySummary(base.copy(requireBiometricLock = true)))
        assertEquals("System · Standard", SettingsFormatting.fontSummary(base))
        assertEquals(
            "Fira Code · Large",
            SettingsFormatting.fontSummary(base.copy(appFont = AppFont.FIRA_CODE, textSize = AppTextSize.LARGE)),
        )
    }

    @Test
    fun terminalLookFallsBackToTheDefaults() {
        assertEquals("Sheprd Dark · System Mono", SettingsFormatting.terminalSummary(UserSettings()))
        assertEquals("Sheprd Dark · Fira Code", SettingsFormatting.terminalSummary(UserSettings(termTheme = "gone", termFont = AppFont.FIRA_CODE)))
        assertEquals(AppFont.VICTOR_MONO, AppRepository.termFont("VICTOR_MONO"))
        for (odd in listOf(null, "COMIC", "SERIF")) assertEquals(AppFont.MONO, AppRepository.termFont(odd))
    }

    @Test
    fun relayUrlValidationRequiresHttpsAndHost() {
        assertTrue(SettingsFormatting.isValidRelayUrl("https://relay.sheprd.org"))
        assertTrue(SettingsFormatting.isValidRelayUrl("  https://custom.relay.net:8443/path  "))
        assertFalse(SettingsFormatting.isValidRelayUrl("http://relay.sheprd.org"))
        assertFalse(SettingsFormatting.isValidRelayUrl("https://"))
        assertFalse(SettingsFormatting.isValidRelayUrl("https://localhost"))
    }
}
