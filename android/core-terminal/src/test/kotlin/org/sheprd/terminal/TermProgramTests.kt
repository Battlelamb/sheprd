package org.sheprd.terminal

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test
import org.sheprd.model.Home.TerminalRow
import org.sheprd.model.Home.TerminalRow.Job
import org.sheprd.terminal.TermProgram.Agent

class TermProgramTests {
    private fun row(vararg panes: String, agent: TerminalRow.DetectedAgent? = null, job: Job? = null) =
        TerminalRow(tab = "t", label = "zsh", panes = panes.map { TerminalRow.Pane(it, job = job) }, agent = agent)

    private fun program(agent: Agent = Agent.None, job: Job? = null) = TermProgram(listed = true, agent = agent, job = job)

    private val closed = TermProgram(listed = false, agent = Agent.Unknown)
    private val claude = Agent.Named("claude")

    @Test
    fun theHomeSaysWhatRuns() {
        val agent = TerminalRow.DetectedAgent(name = "claude", pane = "a")
        assertEquals(closed, TermProgram.of("z", listOf(row("a"))))
        assertEquals(program(claude), TermProgram.of("a", listOf(row("a", "b", agent = agent))))
        assertEquals(program(Agent.Unknown), TermProgram.of("b", listOf(row("a", "b", agent = agent))))
        assertEquals(program(claude), TermProgram.of("a", listOf(row("a", agent = agent.copy(pane = null)))))
        assertEquals(program(job = Job.Idle), TermProgram.of("a", listOf(row("a", job = Job.Idle))))
    }

    @Test
    fun aClosedPaneALeftAgentOrAnEndedCommandIsAnEnd() {
        assertTrue(program().endedIn(closed))
        assertTrue(program(claude).endedIn(program()))
        assertTrue(program(claude).endedIn(program(Agent.Named("codex"))))
        assertTrue(program(job = Job.Running("vim")).endedIn(program(job = Job.Idle)))
        assertTrue(program(job = Job.Running("vim")).endedIn(program(job = Job.Running("ssh"))))
    }

    @Test
    fun whatIsNotSaidOrOnlyStartedIsNot() {
        assertFalse(closed.endedIn(program()))
        assertFalse(program(claude).endedIn(program(Agent.Unknown)))
        assertFalse(program(job = Job.Running("vim")).endedIn(program()))
        assertFalse(program(job = Job.Running("vim")).endedIn(program(job = Job.Other)))
        assertFalse(program(job = Job.Idle).endedIn(program(claude, Job.Running("claude"))))
    }

    @Test
    fun onlyAFreshHomeEndsAProgramAndOnce() {
        val watch = TermProgramWatch()
        assertFalse(watch.ended(program(claude), fresh = false))
        assertFalse(watch.ended(program(), fresh = false))
        assertTrue(watch.ended(program(), fresh = true))
        assertFalse(watch.ended(program(), fresh = true))
    }

    @Test
    fun anUnclearHomeInBetweenHidesNoEnd() {
        val watch = TermProgramWatch()
        watch.ended(program(job = Job.Running("vim")), fresh = true)
        assertFalse(watch.ended(program(job = Job.Other), fresh = true))
        assertTrue(watch.ended(program(job = Job.Idle), fresh = true))
    }
}
