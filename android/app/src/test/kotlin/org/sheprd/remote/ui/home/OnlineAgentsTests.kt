package org.sheprd.remote.ui.home

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test
import org.sheprd.model.DemoData
import org.sheprd.model.Home
import org.sheprd.remote.data.FleetUiState
import org.sheprd.remote.data.MachineLinkState
import org.sheprd.remote.data.MachineState
import org.sheprd.remote.data.UserSettings

class OnlineAgentsTests {
    @Test
    fun cachedChatsAndTerminalAgentsFollowTheirComputerLink() {
        val studio = DemoData.computers.first()
        val laptop = DemoData.computers.last()
        val home = requireNotNull(DemoData.home(studio.device))
        val workspace = home.workspaces.first()
        val terminal = Home.TerminalRow(
            tab = "agent",
            label = "claude",
            panes = listOf(Home.TerminalRow.Pane("p")),
            agent = Home.TerminalRow.DetectedAgent(pane = "p", title = "Review", transcript = true),
        )
        val cached = home.copy(workspaces = listOf(workspace.copy(terminals = listOf(terminal))))
        val offline = MachineState(studio, MachineLinkState.OFFLINE, home = cached)
        val online = MachineState(laptop, MachineLinkState.ONLINE, home = DemoData.home(laptop.device))
        val fleet = FleetUiState(machines = listOf(offline, online))
        val all = fleet.agentListing(UserSettings().onlineOnly)
        assertTrue(all.chatItems.any { it.computer == studio })
        assertEquals(1, all.agentTerminals.size)
        assertEquals(setOf(studio.device), all.offlineDevices())

        val shown = fleet.agentListing(true)
        assertFalse(shown.chatItems.isEmpty())
        assertTrue(shown.chatItems.all { it.computer == laptop })
        assertTrue(shown.agentTerminals.isEmpty())

        val connecting = fleet.copy(machines = listOf(offline.copy(status = MachineLinkState.CONNECTING)))
        assertTrue(connecting.offlineDevices().isEmpty())
        assertTrue(connecting.agentListing(true).chatItems.isEmpty())
        val recovered = fleet.copy(machines = listOf(offline.copy(status = MachineLinkState.ONLINE), online))
        assertTrue(recovered.offlineDevices().isEmpty())
        assertEquals(all.chatItems, recovered.agentListing(true).chatItems)
        assertEquals(all.agentTerminals, recovered.agentListing(true).agentTerminals)
    }
}
