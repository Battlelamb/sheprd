package org.sheprd.model

/**
 * Adds up several computers' usage summaries into one, counting each machine
 * once. Computers sync traces with each other, so one machine's sessions can
 * appear in several computers' summaries; each machine is taken from the
 * computer that reports the most tokens for it, and a computer that also
 * reports machines owned elsewhere is read again for only its own machines,
 * one host-filtered read each. Mirrors iOS `UsageCombine`.
 */
object UsageCombine {
    /** What one computer adds to the combined summary. */
    sealed interface Part {
        /** Its whole summary: every machine in it is its own to count. */
        data object Whole : Part

        /** Only these machines, each read on its own with a host filter. */
        data class Hosts(val hosts: List<String>) : Part

        /** Nothing: every machine in it is counted from another computer. */
        data object Nothing : Part
    }

    /** What to add up: each computer's part, and the computers left out because their summary covers another window. */
    data class Plan(val parts: List<Pair<String, Part>>, val skipped: List<String>)

    /**
     * The combined summary and how much of the fleet it covers: [counted]
     * computers have every needed read in the sum, and [approximate] says the
     * agent, model, or project lists may be off, since a computer listed only
     * its top ones. Machines and sessions belong to one part each, so their
     * lists stay exact.
     */
    data class Combined(val summary: UsageSummary?, val counted: Int, val approximate: Boolean)

    /** The most shares a summary lists, as the server caps them. */
    const val MAX_SHARES = 24

    /** The most top sessions a summary lists, as the server caps them. */
    const val TOP_SESSIONS = 8

    /**
     * Each machine's host id and the device that counts it: the one reporting
     * the most tokens for it, the earlier one on a tie. Reads the uncapped
     * machine list, so no machine is left without an owner; one missing from
     * the capped token list counts as fewer tokens than any listed one.
     */
    fun owners(summaries: List<Pair<String, UsageSummary>>): Map<String, String> {
        val best = HashMap<String, Pair<String, Long>>()
        for ((device, summary) in summaries) {
            val tokens = summary.hosts.groupBy { it.key }.mapValues { (_, shares) -> shares.maxOf { it.tokens } }
            for (id in machineIds(summary)) {
                val used = tokens[id] ?: 0L
                val current = best[id]
                if (current != null && current.second >= used) continue
                best[id] = device to used
            }
        }
        return best.mapValues { it.value.first }
    }

    /**
     * Every machine the computers' all-machines [summaries] list, each once by
     * host id, in the order first seen: the Usage machine picker's entries.
     */
    fun machines(summaries: List<Pair<String, UsageSummary>>): List<UsageMachine> =
        summaries.flatMap { it.second.machines }.distinctBy { it.id }

    /** What [device]'s all-machines [summary] adds, given [owners]. */
    fun part(device: String, summary: UsageSummary, owners: Map<String, String>): Part {
        val ids = machineIds(summary)
        val owned = ids.filter { owners[it] == device }
        return when {
            owned.size == ids.size -> Part.Whole
            owned.isEmpty() -> Part.Nothing
            else -> Part.Hosts(owned)
        }
    }

    /** What to add up from each computer's all-machines summary: those covering the latest window, each with its part. */
    fun plan(wholes: List<Pair<String, UsageSummary>>): Plan {
        val latest = wholes.maxByOrNull { it.second.until }?.second ?: return Plan(emptyList(), emptyList())
        val (fits, skipped) = wholes.partition { sameWindow(it.second, latest) }
        val owners = owners(fits)
        return Plan(fits.map { (device, summary) -> device to part(device, summary, owners) }, skipped.map { it.first })
    }

    /** Adds up what [plan] asks for: whole summaries from [wholes], and each machine read on its own from [host], null while unread. */
    fun combine(plan: Plan, wholes: Map<String, UsageSummary>, host: (device: String, host: String) -> UsageSummary?): Combined {
        val parts = mutableListOf<UsageSummary>()
        var counted = 0
        for ((device, part) in plan.parts) {
            when (part) {
                Part.Whole -> wholes[device]?.let {
                    parts += it
                    counted++
                }
                is Part.Hosts -> {
                    val whole = wholes[device]
                    val fits = part.hosts.mapNotNull { host(device, it) }.filter { whole != null && sameWindow(it, whole) }
                    parts += fits
                    if (fits.size == part.hosts.size) counted++
                }
                Part.Nothing -> counted++
            }
        }
        val approximate = parts.size > 1 && parts.any { summary ->
            listOf(summary.agents, summary.models, summary.projects).any { it.size >= MAX_SHARES }
        }
        return Combined(merge(parts), counted, approximate)
    }

    /**
     * The sum of [summaries], which must cover the same window and not share
     * machines; null for none. Several summaries leave [UsageSummary.previous]
     * null, so no comparison shows: machines idle now are not in the plan, so
     * their earlier use can't be counted once.
     */
    fun merge(summaries: List<UsageSummary>): UsageSummary? {
        val latest = summaries.maxByOrNull { it.until } ?: return null
        if (summaries.size == 1) return latest
        val series = mergedSeries(summaries.map { it.series })
        val totals = summaries.map { it.totals }.reduce(::add)
            .copy(active = series.count { point -> point.agents.any { it.tokens > 0L } }.toLong())
        return UsageSummary(
            range = latest.range,
            since = latest.since,
            until = latest.until,
            bucket = latest.bucket,
            totals = totals,
            previous = null,
            series = series,
            agents = mergedShares(summaries.map { it.agents }),
            models = mergedShares(summaries.map { it.models }),
            hosts = mergedShares(summaries.map { it.hosts }),
            projects = mergedShares(summaries.map { it.projects }),
            sessions = mergedSessions(summaries.flatMap { it.sessions }),
            machines = summaries.flatMap { it.machines }.distinctBy { it.id },
        )
    }

    /** Whether two summaries' series have the same buckets, so their totals cover the same span. */
    internal fun sameWindow(a: UsageSummary, b: UsageSummary): Boolean =
        a.range == b.range && a.bucket == b.bucket && a.series.size == b.series.size &&
            a.series.firstOrNull()?.start == b.series.firstOrNull()?.start &&
            a.series.lastOrNull()?.start == b.series.lastOrNull()?.start

    /** Every machine a summary names: the uncapped machine list, and any with tokens the list lacks. */
    private fun machineIds(summary: UsageSummary): List<String> =
        (summary.machines.map { it.id } + summary.hosts.filter { it.tokens > 0L }.map { it.key }).distinct()

    /** Totals summed, except the active bucket count, which cannot be summed across computers. */
    private fun add(a: UsageTotals, b: UsageTotals) = UsageTotals(
        tokens = UsageTokenCounts(
            input = a.tokens.input + b.tokens.input,
            cacheWrite5m = a.tokens.cacheWrite5m + b.tokens.cacheWrite5m,
            cacheWrite1h = a.tokens.cacheWrite1h + b.tokens.cacheWrite1h,
            cacheRead = a.tokens.cacheRead + b.tokens.cacheRead,
            output = a.tokens.output + b.tokens.output,
            reasoning = a.tokens.reasoning + b.tokens.reasoning,
        ),
        processed = a.processed + b.processed,
        cost = UsageCostBreakdown(
            input = a.cost.input + b.cost.input,
            cacheWrite = a.cost.cacheWrite + b.cost.cacheWrite,
            cacheRead = a.cost.cacheRead + b.cost.cacheRead,
            output = a.cost.output + b.cost.output,
        ),
        fastCost = a.fastCost + b.fastCost,
        fastPremium = a.fastPremium + b.fastPremium,
        cacheSavings = a.cacheSavings + b.cacheSavings,
        unpriced = a.unpriced + b.unpriced,
        sessions = a.sessions + b.sessions,
        active = a.active,
    )

    /** Points summed by bucket start. */
    private fun mergedSeries(all: List<List<UsageSeriesPoint>>): List<UsageSeriesPoint> {
        val byStart = sortedMapOf<Long, LinkedHashMap<String, UsageAgentAmount>>()
        for (series in all) {
            for (point in series) {
                val agents = byStart.getOrPut(point.start) { LinkedHashMap() }
                for (share in point.agents) {
                    val existing = agents[share.agent]
                    agents[share.agent] = existing?.copy(tokens = existing.tokens + share.tokens, cost = existing.cost + share.cost)
                        ?: share
                }
            }
        }
        return byStart.map { (start, agents) -> UsageSeriesPoint(start, agents.values.toList()) }
    }

    /** Shares summed by key, ordered as the server orders them; priced, as on the server, when any of its tokens has a known price. */
    internal fun mergedShares(all: List<List<UsageShare>>): List<UsageShare> {
        val merged = LinkedHashMap<String, UsageShare>()
        for (share in all.flatten()) {
            val existing = merged[share.key]
            merged[share.key] = existing?.copy(
                tokens = existing.tokens + share.tokens,
                cost = existing.cost + share.cost,
                priced = existing.priced || share.priced,
                agent = existing.agent ?: share.agent,
            ) ?: share
        }
        return merged.values.filter { it.tokens > 0L }
            .sortedWith(compareByDescending<UsageShare> { it.cost }.thenByDescending { it.tokens }.thenBy { it.key })
            .take(MAX_SHARES)
    }

    /** The heaviest sessions, each once. */
    private fun mergedSessions(sessions: List<UsageSessionRow>): List<UsageSessionRow> =
        sessions.groupBy { it.id }.values.map { same -> same.maxBy { it.tokens } }
            .sortedWith(compareByDescending<UsageSessionRow> { it.cost }.thenByDescending { it.tokens }.thenBy { it.id })
            .take(TOP_SESSIONS)
}
