package org.sheprd.remote.ui.chat

import org.junit.Assert.assertEquals
import org.junit.Test
import org.sheprd.model.AgentRoute
import org.sheprd.model.Computer
import org.sheprd.model.FileLink
import org.sheprd.model.Fingerprint
import org.sheprd.model.Home
import org.sheprd.model.PaneKey
import org.sheprd.model.ScreenLink
import org.sheprd.model.WorkspaceKey
import org.sheprd.remote.data.MachineLinkState
import org.sheprd.remote.data.MachineState
import org.sheprd.remote.ui.DetailRoute

class ChatLinkOpeningTests {
    private fun machine(device: String, digit: Char, home: Home?) =
        MachineState(Computer(device, device, emptyList(), Fingerprint("$digit".repeat(64))), MachineLinkState.ONLINE, home = home)

    private fun home(pane: String) = Home(
        computer = "x",
        fingerprint = "x",
        connected = true,
        waiting = 0,
        workspaces = listOf(
            Home.Workspace(
                id = "w1",
                label = "relay",
                cwd = "/r",
                terminals = listOf(
                    Home.TerminalRow(
                        tab = "t1",
                        label = "claude",
                        panes = listOf(Home.TerminalRow.Pane(pane)),
                        agent = Home.TerminalRow.DetectedAgent(pane = pane, title = "Review", transcript = true),
                    ),
                ),
            ),
        ),
    )

    // "t7" is 0x74 0x37.
    private val machines = listOf(
        machine("mac", 'a', home("core:0a1b2c3d-7437")),
        machine("linux", 'b', home("p2")),
        machine("new", 'c', null),
    )

    private fun tap(url: String) = ChatLinkOpening.of(ScreenLink.parse(url)!!, "mac", machines)

    @Test
    fun `a pane named as its agent names it opens as the phone lists it`() {
        val key = PaneKey("mac", "core:0a1b2c3d-7437")
        assertEquals(ChatLinkOpening.Opens(AgentRoute.Chat(key, "Review")), tap("sheprd://chat/core:t7"))
        assertEquals(ChatLinkOpening.Opens(AgentRoute.Term(key, "claude")), tap("sheprd://term/core:t7"))
    }

    @Test
    fun `a link opens on the computer it names`() {
        assertEquals(
            ChatLinkOpening.Opens(AgentRoute.Chat(PaneKey("linux", "p2"), "Review")),
            tap("sheprd://chat/p2?on=bbbbbbbbbbbbbbbb"),
        )
        assertEquals(
            ChatLinkOpening.Opens(AgentRoute.Changes(WorkspaceKey("linux", "w1"))),
            tap("sheprd://changes/w1?on=bbbbbbbbbbbbbbbb"),
        )
    }

    @Test
    fun `a link that leads nowhere says why`() {
        assertEquals(
            ChatLinkOpening.Refused("That is on a computer this phone is not paired with."),
            tap("sheprd://workspace/w1?on=dddddddddddddddd"),
        )
        assertEquals(ChatLinkOpening.Refused("new is not connected yet."), tap("sheprd://workspace/w1?on=cccccccccccccccc"))
        assertEquals(ChatLinkOpening.Refused("That is no longer on mac."), tap("sheprd://chat/p2"))
    }

    @Test
    fun `a file link in a remote chat opens the remote file route with line range`() {
        val ws = Home.Workspace(
            id = "w1",
            label = "relay",
            branch = "topic",
            cwd = "/Users/penso/repo",
        )
        val mac = machine("mac", 'a', Home(computer = "mac", fingerprint = "x", connected = true, waiting = 0, workspaces = listOf(ws)))
        val offline = machine("off", 'b', null)
        val link = FileLink.parse("file:///Users/penso/repo/crates/app/home.rs#L234-L305")!!

        assertEquals(
            ChatFileOpening.Opens(
                DetailRoute.Files(
                    key = WorkspaceKey("mac", "w1"),
                    branch = "topic",
                    checkout = "",
                    path = "crates/app/home.rs",
                    line = 234,
                    endLine = 305,
                    absolutePath = "/Users/penso/repo/crates/app/home.rs",
                ),
            ),
            ChatFileOpening.of(link, "mac", ws, listOf(mac, offline)),
        )
        assertEquals(
            ChatFileOpening.Refused("off is not connected yet."),
            ChatFileOpening.of(link, "off", null, listOf(mac, offline)),
        )
        assertEquals(
            ChatFileOpening.Refused("That file is outside mac’s open workspaces."),
            ChatFileOpening.of(FileLink.parse("file:///etc/hosts")!!, "mac", ws, listOf(mac, offline)),
        )
    }
}
