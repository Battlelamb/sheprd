package org.sheprd.terminal

import org.sheprd.model.Home

/**
 * What a computer's home says runs in one pane (iOS `TermProgram`), compared
 * across a lost link: input typed for one program must not reach whatever
 * follows it.
 */
data class TermProgram(val listed: Boolean, val agent: Agent, val job: Home.TerminalRow.Job? = null) {
    sealed class Agent {
        /** The home cannot tell: it names one agent for a whole tab. */
        data object Unknown : Agent()
        data object None : Agent()
        data class Named(val name: String?) : Agent()
    }

    /**
     * Whether what ran here is known to be gone in [later]: the pane closed,
     * its agent left or was replaced, or its command ended. What a computer
     * does not say never counts, and neither does a program started from a
     * shell that was waiting.
     */
    fun endedIn(later: TermProgram): Boolean {
        if (!listed) return false
        if (!later.listed) return true
        if (agent is Agent.Named && later.agent != Agent.Unknown && later.agent != agent) return true
        return job is Home.TerminalRow.Job.Running && later.job != null &&
            later.job != Home.TerminalRow.Job.Other && later.job != job
    }

    /** This, with what it does not say taken from [earlier]. */
    fun filledFrom(earlier: TermProgram): TermProgram = if (!listed || !earlier.listed) this else copy(
        agent = if (agent == Agent.Unknown) earlier.agent else agent,
        job = if (job == null || job == Home.TerminalRow.Job.Other) earlier.job ?: job else job,
    )

    companion object {
        fun of(pane: String, terminals: List<Home.TerminalRow>): TermProgram {
            val row = terminals.firstOrNull { row -> row.panes.any { it.pane == pane } }
                ?: return TermProgram(listed = false, agent = Agent.Unknown)
            val found = row.agent
            val alone = row.panes.size == 1
            val agent = when {
                found == null -> Agent.None
                found.pane?.let { it == pane } ?: alone -> Agent.Named(found.name)
                alone -> Agent.None
                else -> Agent.Unknown
            }
            return TermProgram(listed = true, agent = agent, job = row.panes.first { it.pane == pane }.job)
        }
    }
}

/** Follows what runs in one pane, home by home, to tell when it ended. */
class TermProgramWatch {
    private var last: TermProgram? = null

    /** Whether the program ended by [current]; a home that is not [fresh] is from before the link dropped and tells nothing. */
    fun ended(current: TermProgram, fresh: Boolean): Boolean {
        val before = last
        if (before != null && !fresh) return false
        last = if (before == null || before.endedIn(current)) current else current.filledFrom(before)
        return before?.endedIn(current) == true
    }
}
