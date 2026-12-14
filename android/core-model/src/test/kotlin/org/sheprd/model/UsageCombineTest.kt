package org.sheprd.model

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertSame
import org.junit.Assert.assertTrue
import org.junit.Test

class UsageCombineTest {
    /** A summary whose listed hosts used [hosts] tokens, with [unlisted] machines past the capped token list, over buckets [starts]. */
    private fun summary(
        hosts: List<Pair<String, Long>>,
        unlisted: List<String> = emptyList(),
        starts: List<Long> = listOf(1L, 2L),
        perBucket: Long = 0L,
        sessions: List<Pair<String, Long>> = emptyList(),
        projects: Int = 1,
        until: Long = 1000L,
    ): UsageSummary {
        val processed = hosts.sumOf { it.second }
        return UsageSummary(
            range = "7d",
            since = starts.firstOrNull() ?: 0L,
            until = until,
            totals = UsageTotals(processed = processed, cost = UsageCostBreakdown(output = processed.toDouble()), sessions = sessions.size.toLong(), active = 1L),
            previous = UsageTotals(processed = 1L, active = 2L),
            series = starts.map { UsageSeriesPoint(it, if (perBucket > 0L) listOf(UsageAgentAmount("claude", perBucket, 1.0)) else emptyList()) },
            agents = listOf(UsageShare("claude", tokens = processed, cost = processed.toDouble())),
            hosts = hosts.map { UsageShare(it.first, tokens = it.second, cost = it.second.toDouble()) },
            projects = (0 until projects).map { UsageShare("p$it", tokens = 1L, cost = 1.0) },
            sessions = sessions.map { UsageSessionRow(it.first, tokens = it.second, cost = it.second.toDouble()) },
            machines = (hosts.map { it.first } + unlisted).map { UsageMachine(it) },
        )
    }

    @Test
    fun eachMachineIsOwnedByTheComputerWithTheMostOfIt() {
        val a = summary(listOf("a" to 100L, "b" to 10L))
        val b = summary(listOf("b" to 50L))
        val owners = UsageCombine.owners(listOf("A" to a, "B" to b))
        assertEquals(mapOf("a" to "A", "b" to "B"), owners)
        assertEquals(UsageCombine.Part.Hosts(listOf("a")), UsageCombine.part("A", a, owners))
        assertEquals(UsageCombine.Part.Whole, UsageCombine.part("B", b, owners))
    }

    @Test
    fun aComputerWithOnlySyncedMachinesAddsNothing() {
        val a = summary(listOf("a" to 100L))
        val b = summary(listOf("a" to 100L))
        val owners = UsageCombine.owners(listOf("A" to a, "B" to b))
        assertEquals(mapOf("a" to "A"), owners)
        assertEquals(UsageCombine.Part.Nothing, UsageCombine.part("B", b, owners))
    }

    @Test
    fun machinesPastTheTokenListCapAreOwnedOnce() {
        val a = summary(listOf("a" to 100L), unlisted = listOf("x"))
        val b = summary(listOf("x" to 5L))
        val owners = UsageCombine.owners(listOf("A" to a, "B" to b))
        assertEquals("B", owners["x"])
        assertEquals(UsageCombine.Part.Hosts(listOf("a")), UsageCombine.part("A", a, owners))
    }

    @Test
    fun missingMachineReadsAreNotCounted() {
        val a = summary(listOf("a" to 100L, "b" to 10L))
        val b = summary(listOf("b" to 50L))
        val plan = UsageCombine.plan(listOf("A" to a, "B" to b))
        val unread = UsageCombine.combine(plan, mapOf("A" to a, "B" to b)) { _, _ -> null }
        assertEquals(1, unread.counted)
        assertEquals(50L, unread.summary?.totals?.processed)
        val hostA = summary(listOf("a" to 100L))
        val read = UsageCombine.combine(plan, mapOf("A" to a, "B" to b)) { device, host -> hostA.takeIf { device == "A" && host == "a" } }
        assertEquals(2, read.counted)
        assertEquals(150L, read.summary?.totals?.processed)
    }

    @Test
    fun summariesOfAnotherWindowAreSkipped() {
        val a = summary(listOf("a" to 10L), starts = listOf(2L, 3L), until = 2000L)
        val old = summary(listOf("b" to 10L), starts = listOf(1L, 2L), until = 1000L)
        val plan = UsageCombine.plan(listOf("A" to a, "B" to old))
        assertEquals(listOf("B"), plan.skipped)
        val combined = UsageCombine.combine(plan, mapOf("A" to a, "B" to old)) { _, _ -> null }
        assertEquals(1, combined.counted)
        assertSame(a, combined.summary)
    }

    @Test
    fun mergeSumsTotalsSeriesAndShares() {
        val a = summary(listOf("a" to 30L), perBucket = 10L, sessions = listOf("s1" to 30L))
        val b = summary(listOf("b" to 5L), perBucket = 5L, sessions = listOf("s2" to 5L), until = 2000L)
        val merged = UsageCombine.merge(listOf(a, b))!!
        assertEquals(35L, merged.totals.processed)
        assertEquals(35.0, merged.totals.cost.total, 0.0)
        assertEquals(2L, merged.totals.sessions)
        assertEquals(2000L, merged.until)
        assertEquals(listOf(1L, 2L), merged.series.map { it.start })
        assertEquals(15.0, merged.series[0].total(UsageMetric.TOKENS), 0.0)
        assertEquals(2L, merged.totals.active)
        // The previous span can't be counted once, so no comparison shows.
        assertNull(merged.previous)
        assertEquals(listOf(35L), merged.agents.map { it.tokens })
        assertEquals(listOf("a", "b"), merged.hosts.map { it.key })
        assertEquals(listOf("s1", "s2"), merged.sessions.map { it.id })
        assertEquals(listOf("a", "b"), merged.machines.map { it.id })
    }

    @Test
    fun aShareIsPricedWhenAnyPartIsPriced() {
        val merged = UsageCombine.mergedShares(
            listOf(
                listOf(UsageShare("claude", tokens = 5L, cost = 2.0, priced = true)),
                listOf(UsageShare("claude", tokens = 5L, cost = 0.0, priced = false)),
            ),
        )
        assertTrue(merged.first().priced)
    }

    @Test
    fun cappedListsMarkTheSumApproximate() {
        val a = summary(listOf("a" to 1L), projects = UsageCombine.MAX_SHARES)
        val b = summary(listOf("b" to 1L))
        val plan = UsageCombine.plan(listOf("A" to a, "B" to b))
        assertTrue(UsageCombine.combine(plan, mapOf("A" to a, "B" to b)) { _, _ -> null }.approximate)
        val alone = UsageCombine.plan(listOf("A" to a))
        assertFalse(UsageCombine.combine(alone, mapOf("A" to a)) { _, _ -> null }.approximate)
    }

    @Test
    fun machinePickerListsEachMachineOnceAcrossComputers() {
        val a = summary(listOf("a" to 100L, "b" to 10L), unlisted = listOf("x"))
        val b = summary(listOf("b" to 50L, "c" to 5L))
        assertEquals(listOf("a", "b", "x", "c"), UsageCombine.machines(listOf("A" to a, "B" to b)).map { it.id })
        assertEquals(emptyList<UsageMachine>(), UsageCombine.machines(emptyList()))
    }

    @Test
    fun mergeOfOneIsItself() {
        val a = summary(listOf("a" to 30L))
        assertSame(a, UsageCombine.merge(listOf(a)))
        assertNull(UsageCombine.merge(emptyList()))
    }
}
