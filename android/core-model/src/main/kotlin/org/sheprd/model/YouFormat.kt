package org.sheprd.model

import java.math.BigDecimal
import java.math.RoundingMode
import java.text.NumberFormat
import java.time.Instant
import java.time.ZoneId
import java.time.format.DateTimeFormatter
import java.util.Locale

/** Text for the Usage screen's You page, shared with its tests. */
object YouFormat {
    private const val HOUR_MS = 3_600_000.0
    private const val MINUTE_MS = 60_000.0

    /** A duration: `42 min` under an hour, `3.4 h` under ten, then `163 h`. */
    fun duration(ms: Long): String {
        val value = ms.coerceAtLeast(0L).toDouble()
        val hours = value / HOUR_MS
        val minutes = Math.round(value / MINUTE_MS)
        return when {
            minutes < 60L -> "$minutes min"
            hours < 10.0 -> {
                val text = String.format(Locale.ROOT, "%.1f", hours)
                if (text == "10.0") "10 h" else "$text h"
            }
            else -> "${Math.round(hours)} h"
        }
    }

    /** Agent hours per hour of yours: `2.4×`, or a note until both are measured. */
    fun leverage(value: Double?): String =
        if (value == null || !value.isFinite() || value <= 0.0) "Not enough yet" else "${String.format(Locale.ROOT, "%.1f", value)}×"

    /** A count with grouping: `189,402`. */
    fun count(value: Long): String = NumberFormat.getIntegerInstance(Locale.US).format(value)

    /** A desktop action name for people: `NewWorktree` → `New Worktree`. */
    fun commandName(name: String): String {
        val words = StringBuilder()
        name.forEachIndexed { index, char ->
            val prev = name.getOrNull(index - 1)
            val next = name.getOrNull(index + 1)
            val boundary = index > 0 && char.isUpperCase() && prev != null && prev != ' ' &&
                (prev.isLowerCase() || prev.isDigit() || (next != null && next.isLowerCase()))
            if (boundary) words.append(' ')
            words.append(char)
        }
        return words.toString().replace('_', ' ').trim()
    }

    /** Where a prompt was sent from, for people. */
    fun deviceName(label: String): String = when (label) {
        "desktop" -> "Sheprd desktop"
        "phone_app" -> "Sheprd on a phone"
        "terminal" -> "Sheprd terminal"
        "other" -> "Straight in the agent"
        else -> label
    }

    /** Pointer travel: `840 m`, then `3.2 km`. */
    fun distance(meters: Double): String {
        val value = if (meters.isFinite()) meters.coerceAtLeast(0.0) else 0.0
        return if (value < 1_000.0) "${Math.round(value)} m" else "${UsageFormat.oneDecimal(value / 1_000.0)} km"
    }

    /** A 0–100 share with one decimal: `86.8%`, or a dash without data. */
    fun share(percent: Double?): String =
        if (percent == null || !percent.isFinite()) "—" else "${String.format(Locale.ROOT, "%.1f", percent)}%"

    /** A day for the chart's detail line: `Nov 15`; pass the summary's [YouSummary.zone]. */
    fun day(atMs: Long, zone: ZoneId): String =
        DateTimeFormatter.ofPattern("MMM d", Locale.US).format(Instant.ofEpochMilli(atMs).atZone(zone))

    /** A full date for the footer: `Jul 17, 2026`; pass the summary's [YouSummary.zone]. */
    fun date(atMs: Long, zone: ZoneId): String =
        DateTimeFormatter.ofPattern("MMM d, yyyy", Locale.US).format(Instant.ofEpochMilli(atMs).atZone(zone))

    /** The selected day of the Hours per day chart. */
    fun dayDetail(day: YouDay, zone: ZoneId): String {
        val prompts = if (day.prompts == 1L) "1 prompt" else "${count(day.prompts)} prompts"
        return "${day(day.at, zone)} · you ${duration(day.activeMs)} · agents ${duration(day.agentMs)} · $prompts"
    }

    /**
     * A daily average as people say it: `25 min` under an hour, then `3.4 h`. Exact ties round
     * to even, as the computer's Rust formatting does, so the post text matches its own.
     */
    fun perDay(ms: Long): String {
        val minutes = ms.coerceAtLeast(0L) / 60_000L
        if (minutes < 60L) return "$minutes min"
        return "${BigDecimal(ms / HOUR_MS).setScale(1, RoundingMode.HALF_EVEN).toPlainString()} h"
    }

    /** Whole hours for the share text: rounded down, but at least 1 when any time was measured. */
    fun wholeHours(ms: Long): Long = if (ms <= 0L) 0L else maxOf(1L, ms / 3_600_000L)

    /**
     * The post text shared with the You card, e.g. `My last 30 days with Sheprd: 2,876 prompts,
     * 2.4× leverage (387 agent hours to my 164), 1.9 h a day, a 30-day streak. https://sheprd.org`.
     * The leverage clause is left out until it is known, the daily average under a minute or
     * without history, and the streak clause for streaks of a day or less.
     */
    fun shareText(summary: YouSummary, range: YouRange): String {
        val period = when (range) {
            YouRange.WEEK -> "week"
            YouRange.MONTH -> "last 30 days"
            YouRange.QUARTER -> "last 90 days"
            YouRange.YEAR -> "year"
        }
        val totals = summary.totals
        val parts = mutableListOf("${count(totals.prompts)} prompts")
        summary.leverage?.let { leverage ->
            val value = String.format(Locale.ROOT, "%.1f", leverage)
            parts += "$value× leverage (${count(wholeHours(totals.agentMs))} agent hours to my ${count(wholeHours(totals.activeMs))})"
        }
        val daily = summary.daily
        if (daily.days > 0L && daily.activeMs >= 60_000L) parts += "${perDay(daily.activeMs)} a day"
        if (summary.streak.current > 1L) parts += "a ${count(summary.streak.current)}-day streak"
        return "My $period with Sheprd: ${parts.joinToString(", ")}. https://sheprd.org"
    }

    /** `41 days`, `1 day`. */
    fun days(value: Long): String = if (value == 1L) "1 day" else "${count(value)} days"
}
