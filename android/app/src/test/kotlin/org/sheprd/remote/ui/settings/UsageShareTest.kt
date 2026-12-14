package org.sheprd.remote.ui.settings

import kotlinx.coroutines.test.runTest
import org.junit.Assert.assertArrayEquals
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import org.sheprd.model.Computer
import org.sheprd.model.Fingerprint
import org.sheprd.model.UsageMachine
import org.sheprd.model.UsageRange
import org.sheprd.model.UsageShare
import org.sheprd.model.UsageSummary
import org.sheprd.model.UsageTotals
import org.sheprd.model.YouRange
import org.sheprd.model.YouSummary
import org.sheprd.model.YouTotals
import org.sheprd.remote.data.MachineLinkState
import org.sheprd.remote.data.MachineState
import org.sheprd.remote.net.CardDesignNotDrawnException
import org.sheprd.remote.net.RemoteStatusException

class UsageShareTest {
    private fun machine(id: String, online: Boolean = true) = MachineState(
        computer = Computer(device = id, name = "Host $id", origins = listOf("https://192.168.1.10:7443"), fingerprint = Fingerprint("abcdef0123456789")),
        status = if (online) MachineLinkState.ONLINE else MachineLinkState.OFFLINE,
    )

    private val online: (MachineState) -> Boolean = { it.status == MachineLinkState.ONLINE }

    @Test
    fun youScopeAddsUpEveryComputerByDefault() {
        val machines = listOf(machine("a", online = false), machine("b"))
        assertNull(youScope(emptyList(), null, online))
        assertTrue(youScope(machines, null, online)!!.all)
        assertTrue(youScope(machines, UsageShareSelection.ALL_COMPUTERS, online)!!.all)
        assertEquals("a", youScope(machines, "a", online)!!.device)
        // One computer alone is shown as itself, whatever was picked before.
        assertEquals("a", youScope(listOf(machine("a")), UsageShareSelection.ALL_COMPUTERS, online)!!.device)
        // A computer no longer paired falls back to the first online one.
        assertEquals("b", youScope(machines, "gone", online)!!.device)
    }

    @Test
    fun costShownIsWhatTheTabShows() {
        fun summary(host: String, tokens: Long) = UsageSummary(
            range = "30d",
            totals = UsageTotals(processed = tokens),
            hosts = listOf(UsageShare(host, tokens = tokens)),
            machines = listOf(UsageMachine(host)),
        )
        val entries = mapOf(
            UsageActivityKey("a", UsageRange.MONTH, null) to UsageActivityEntry(summary = summary("ha", 10L)),
            UsageActivityKey("b", UsageRange.MONTH, null) to UsageActivityEntry(summary = summary("hb", 5L)),
            UsageActivityKey("b", UsageRange.MONTH, "hb") to UsageActivityEntry(summary = summary("hb", 5L)),
        )
        val both = listOf(machine("a"), machine("b"))
        val all = costShown(entries, both, UsageRange.MONTH, null, online)!!
        assertEquals(15L, all.summary.totals.processed)
        assertEquals(listOf("a", "b"), all.targets)
        // A machine picked across computers is drawn by the computer that counts it.
        val one = costShown(entries, both, UsageRange.MONTH, "hb", online)!!
        assertEquals(listOf("b"), one.targets)
        assertEquals("Host b", one.name)
        val alone = costShown(entries, listOf(machine("a")), UsageRange.MONTH, null, online)!!
        assertEquals(10L, alone.summary.totals.processed)
        assertEquals(listOf("a"), alone.targets)

        val offline = listOf(machine("a", false), machine("b", false))
        val cached = costShown(entries, offline, UsageRange.MONTH, null, online)!!
        assertEquals(all.summary, cached.summary)
        assertTrue(cached.targets.isEmpty())
        assertEquals(one.summary, costShown(entries, offline, UsageRange.MONTH, "hb", online)?.summary)
        assertNull(costShown(entries, offline, UsageRange.WEEK, null, online))
        assertNull(costShown(entries, offline, UsageRange.MONTH, "unknown", online))
    }

    @Test
    fun failedRefreshDoesNotBlockOfflineYouCard() {
        val shown = youScope(listOf(machine("a", false)), null, online)!!
        val summary = YouSummary(totals = YouTotals(prompts = 42))
        val entries = mapOf(UsageYouKey("a", YouRange.MONTH) to UsageLoadEntry(summary = summary, error = "Offline"))
        assertEquals(summary, shown.cached(entries, YouRange.MONTH, listOf("a")))
        assertNull(shown.cached(entries, YouRange.WEEK, listOf("a")))
        val all = youScope(listOf(machine("a", false), machine("b", false)), null, online)!!
        assertEquals(42L, all.cached(entries, YouRange.MONTH, listOf("a", "b"))?.totals?.prompts)
    }

    @Test
    fun postedCardsTryTheNextComputerOnlyWhenOneCannotDrawIt() = runTest {
        val png = byteArrayOf(1, 2, 3)
        val asked = mutableListOf<String>()
        val result = postToFirst(listOf("old", "down", "new")) { device ->
            asked += device
            when (device) {
                "old" -> Result.failure(RemoteStatusException(405, "Method Not Allowed"))
                "down" -> Result.failure(java.io.IOException("unreachable"))
                else -> Result.success(png)
            }
        }
        assertEquals(listOf("old", "down", "new"), asked)
        assertArrayEquals(png, (result as PostedCard.Image).bytes)

        val none = postToFirst(listOf("a", "b")) { Result.failure(RemoteStatusException(404, "Not Found")) }
        assertEquals(PostedCard.NotThere, none)

        val failed = postToFirst(listOf("a", "b")) {
            if (it == "a") Result.failure(RemoteStatusException(500, "boom")) else Result.failure(RemoteStatusException(404, "Not Found"))
        }
        assertEquals(PostedCard.Failure(YouShareFailure.Failed("boom")), failed)

        val classic = postToFirst(listOf("a", "b")) { Result.failure(CardDesignNotDrawnException("classic")) }
        assertEquals(PostedCard.Failure(YouShareFailure.ClassicOnly), classic)
    }
}
