package org.sheprd.remote.ui

import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Test
import org.sheprd.model.Computer
import org.sheprd.model.Fingerprint
import org.sheprd.model.Home
import org.sheprd.model.ProviderReading
import org.sheprd.model.ProviderUsage
import org.sheprd.model.UsageWindow
import org.sheprd.remote.data.GitHubLeaseInfo
import org.sheprd.remote.data.MachineLinkState
import org.sheprd.remote.data.MachineState
import org.sheprd.remote.data.UserSettings
import org.sheprd.remote.ui.account.accountLink
import org.sheprd.remote.ui.account.accountPerson
import org.sheprd.remote.ui.account.computerLine
import org.sheprd.remote.ui.account.tightestAccounts
import org.sheprd.remote.ui.account.troubleLine
import org.sheprd.remote.ui.account.usageLine
import org.sheprd.remote.ui.design.AccountFace
import org.sheprd.remote.ui.design.AccountLink
import org.sheprd.remote.ui.design.AccountPerson

class AccountModelsTests {
    private val studio = Computer(device = "studio", name = "studio", origins = emptyList(), fingerprint = Fingerprint.parse("aa".repeat(32))!!)

    private fun machines(vararg links: MachineLinkState) = links.map { MachineState(studio, status = it) }

    @Test
    fun `the avatar's dot shows the computer that needs a look over one connecting`() {
        assertEquals(AccountLink.CONNECTED, accountLink(machines(MachineLinkState.ONLINE)))
        assertEquals(AccountLink.CONNECTING, accountLink(machines(MachineLinkState.ONLINE, MachineLinkState.CONNECTING)))
        for (trouble in listOf(MachineLinkState.REVOKED, MachineLinkState.OUTDATED)) {
            assertEquals(AccountLink.ATTENTION, accountLink(machines(MachineLinkState.CONNECTING, trouble)))
        }
    }

    @Test
    fun `a computer merely offline needs no look`() {
        val mixed = accountLink(machines(MachineLinkState.ONLINE, MachineLinkState.OFFLINE, MachineLinkState.OFFLINE))
        assertEquals(AccountLink.CONNECTED, mixed)
        assertEquals("Connected", mixed.label)
        assertEquals(AccountLink.CONNECTING, accountLink(machines(MachineLinkState.CONNECTING, MachineLinkState.OFFLINE)))
        assertEquals(AccountLink.OFFLINE, accountLink(machines(MachineLinkState.OFFLINE, MachineLinkState.OFFLINE)))
        assertEquals(AccountLink.ATTENTION, accountLink(machines(MachineLinkState.OFFLINE, MachineLinkState.REVOKED)))
    }

    @Test
    fun `the sheet says what the exclamation mark is about`() {
        assertNull(troubleLine(machines(MachineLinkState.ONLINE, MachineLinkState.CONNECTING)))
        assertNull(troubleLine(machines(MachineLinkState.OFFLINE, MachineLinkState.OFFLINE, MachineLinkState.ONLINE)))
        assertEquals("1 needs an update", troubleLine(machines(MachineLinkState.OFFLINE, MachineLinkState.OUTDATED)))
        assertEquals("1 unpaired · 2 need an update", troubleLine(machines(MachineLinkState.REVOKED, MachineLinkState.OUTDATED, MachineLinkState.OUTDATED)))
    }

    @Test
    fun `an unreachable computer says why instead of counting agents`() {
        assertEquals("Offline", computerLine(machines(MachineLinkState.OFFLINE).single()))
        assertEquals("Idle", computerLine(machines(MachineLinkState.ONLINE).single()))
    }

    @Test
    fun `usage lists every account with a limit, tightest first, one on two computers once`() {
        fun reading(id: String, used: Double) =
            ProviderReading(id = id, name = id, email = "$id@example.org", windows = listOf(UsageWindow(label = "Weekly", usedPercent = used)))
        val first = ProviderUsage(providers = listOf(reading("codex", 20.0), reading("claude", 80.0), ProviderReading("openrouter", "OpenRouter")))
        val second = ProviderUsage(providers = listOf(reading("claude", 80.0), reading("gemini", 50.0)))
        assertEquals(listOf("claude", "gemini", "codex"), tightestAccounts(listOf(first, second), nowMs = 0).map { it.id })
    }

    private fun lease(login: String, host: String = "github.com") = GitHubLeaseInfo(host = host, login = login, computerName = "studio")

    @Test
    fun `the account signed in on the phone wins over a lent one`() {
        val own = UserSettings(githubToken = "t", githubLogin = "octocat")
        assertEquals("octocat", accountPerson(own, emptyList(), lease("hubot"))?.login)
        // A login left from before signing out names no one.
        assertEquals("hubot", accountPerson(own.copy(githubToken = ""), emptyList(), lease("hubot"))?.login)
        assertNull(accountPerson(UserSettings(), emptyList(), lease("hubot", host = "git.example.org")))
    }

    @Test
    fun `a computer offering its account names the person before anything is lent`() {
        val home = Home(computer = "studio", fingerprint = "aa", connected = true, waiting = 0, githubHosts = listOf(Home.GitHubAccount("github.com", "octocat")))
        val person = accountPerson(UserSettings(), listOf(MachineState(studio, home = home)), null)
        assertEquals("https://github.com/octocat.png?size=192", person?.photo)
    }

    @Test
    fun `only a plain github dot com login gets a picture`() {
        assertNull(accountPerson(UserSettings(githubHost = "git.example.org"), emptyList(), lease("octocat", "git.example.org"))?.photo)
        assertNull(accountPerson(UserSettings(), emptyList(), lease("../evil"))?.photo)
        assertNull(accountPerson(UserSettings(), emptyList(), lease("app[bot]"))?.photo)
    }

    @Test
    fun `GitHub connected without a name is not the same as no connection`() {
        assertNull(accountPerson(UserSettings(), listOf(MachineState(studio)), null))
        assertEquals(AccountPerson(login = null), accountPerson(UserSettings(githubToken = "t"), emptyList(), null))
        assertEquals(AccountPerson(login = null), accountPerson(UserSettings(), emptyList(), lease("")))
    }

    @Test
    fun `the avatar shows GitHub's mark only while a picture may still come`() {
        val pictured = AccountPerson("octocat", photo = "https://github.com/octocat.png")
        assertEquals(AccountFace.FIGURE, AccountFace.of(null, photoFailed = false))
        assertEquals(AccountFace.GITHUB, AccountFace.of(AccountPerson(login = null), photoFailed = false))
        assertEquals(AccountFace.GITHUB, AccountFace.of(pictured, photoFailed = false))
        assertEquals(AccountFace.INITIAL, AccountFace.of(pictured, photoFailed = true))
        assertEquals(AccountFace.INITIAL, AccountFace.of(AccountPerson("octocat"), photoFailed = false))
    }

    @Test
    fun `a plan limit says when it resets, if it does`() {
        val window = UsageWindow(label = "Weekly", usedPercent = 62.0, resetsAtMs = 2 * 3_600_000L)
        assertEquals("62% used · resets in 2h 0m", usageLine(window, nowMs = 0))
        assertEquals("62% used", usageLine(window.copy(resetsAtMs = null), nowMs = 0))
        assertEquals("62% used", usageLine(window, nowMs = 3 * 3_600_000L))
    }
}
