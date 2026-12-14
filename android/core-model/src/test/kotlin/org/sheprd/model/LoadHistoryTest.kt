package org.sheprd.model

import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test

class LoadHistoryTest {
    private fun daily(cpu: Int, memory: Int, days: Int = 14) =
        LoadHistory(1440, 0L, List(days) { cpu }, List(days) { memory })

    @Test fun decodesGapsAndDoesNotCountThemAsDays() {
        val reading = SheprdJson.decodeFromString<LoadHistory>(
            """{"step_minutes":1440,"end_ms":0,"cpu":[91,null,99],"memory":[90,null,95]}""",
        )
        assertEquals(listOf(91, null, 99), reading.cpu)
        assertTrue(reading.advice().startsWith("Collecting"))
        assertTrue(daily(99, 99).copy(stepMinutes = 30).advice().startsWith("Collecting"))
    }

    @Test fun adviceUsesRecentDailyPeaksAndIgnoresStalePressure() {
        assertTrue(daily(64, 64).advice().startsWith("Room"))
        assertTrue(daily(65, 52).advice().startsWith("Getting tight"))
        assertTrue(daily(80, 83).advice().startsWith("Consider more CPU"))
        assertTrue(daily(99, 85).advice().startsWith("Consider more RAM"))
        val stale = daily(40, 40).copy(memory = List(16) { 99 } + List(14) { 40 }, cpu = List(30) { 40 })
        assertTrue(stale.advice().startsWith("Room"))
    }

    @Test fun everyRangeUsesTheServersBucketSize() {
        val histories = UsageRange.entries.map { LoadHistory.demo(it, true, 1_800_000_000_000L) }
        assertEquals(listOf(48, 42, 30, 45), histories.map { it.cpu.size })
        assertEquals(listOf(30, 240, 1440, 2880), histories.map { it.stepMinutes })
    }
}
