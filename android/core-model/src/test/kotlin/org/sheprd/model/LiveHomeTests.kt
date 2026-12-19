package org.sheprd.model

import org.junit.Assert.assertEquals
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertThrows
import org.junit.Assert.assertTrue
import org.junit.Test
import java.io.File

/**
 * `home_changes.json` is what the daemon sends after `home.json` once its
 * second workspace was renamed and one more agent waits
 * (`native/tests/changed_homes.rs`).
 */
class LiveHomeTests {
    @Test
    fun originUsesTheDirectCreatorAndNeverFallsBackToAnotherChat() {
        val home = (LiveHome().event(v2("home")) as LiveEvent.HomeEvent).home
        val parent = home.workspaces.first().chats.first()
        val child = Home.ChatRow(pane = "child", tab = "t", title = parent.title, creator = parent.labelTarget)
        assertEquals(parent, home.originOf(child))
        assertNull(home.originOf(child.copy(creator = "gone", coordinator = parent.labelTarget)))
        assertNull(home.originOf(child.copy(labelTarget = parent.labelTarget)))
        assertEquals(parent, home.originOf(child.copy(creator = null, coordinator = parent.labelTarget)))
    }

    private fun v2(name: String): String {
        val path = "ios/SheprdRemoteCore/Tests/SheprdRemoteCoreTests/Fixtures/v2/$name.json"
        val file = listOf(File("../../$path"), File("../$path"), File(path)).firstOrNull { it.exists() }
            ?: error("$path not found from ${File(".").absolutePath}")
        return file.readText()
    }

    @Test
    fun aChangeReadsAsTheWholeHomeItMakes() {
        val live = LiveHome()
        val first = (live.event(v2("home")) as LiveEvent.HomeEvent).home
        val home = (live.event(v2("home_changes")) as LiveEvent.HomeEvent).home
        assertEquals(listOf("w1", "w2", "w3"), home.workspaces.map { it.id })
        assertEquals("moltis (renamed)", home.workspaces[1].label)
        assertEquals(first.workspaces[0], home.workspaces[0])
        assertEquals(first.workspaces[2], home.workspaces[2])
        assertEquals(first.waiting + 1, home.waiting)
    }

    /** Without a whole home first there is nothing to build on: the socket must close. */
    @Test
    fun aChangeWithoutAHomeIsLost() {
        assertThrows(HomeChangesLost::class.java) { LiveHome().event(v2("home_changes")) }
    }

    @Test
    fun aChangeNamingAnUnknownWorkspaceIsLost() {
        val changes = SheprdJson.decodeFromString(HomeChanges.serializer(), v2("home_changes"))
        val home = (SheprdJson.decodeFromString<LiveEvent>(v2("home")) as LiveEvent.HomeEvent).home
        assertNotNull(changes.appliedTo(home))
        assertNull(changes.copy(order = changes.order + "w9").appliedTo(home))
    }

    @Test
    fun otherMessagesPassThroughAndUnknownOnesAreSkipped() {
        val live = LiveHome()
        assertTrue(live.event(v2("term_screen")) is LiveEvent.TermScreenEvent)
        assertNull(live.event("""{"type":"something_newer"}"""))
        assertNull(live.event("not json"))
    }

    @Test
    fun aHomeSubscriptionAsksForChanges() {
        val expected = SheprdJson.parseToJsonElement(v2("subscribe_home_changes"))
        assertEquals(expected, LiveRequest.Subscribe(LiveView.Home).toJsonObject())
    }

    @Test
    fun aHomeWithWorkspaceGitHubRepoDecodes() {
        val live = LiveHome()
        val raw = """
            {
              "type": "home",
              "home": {
                "api": 1,
                "computer": "m4max",
                "fingerprint": "0123456789ABCDEF0123456789ABCDEF0123456789ABCDEF0123456789ABCDEF",
                "connected": true,
                "waiting": 0,
                "workspaces": [
                  {
                    "id": "w1",
                    "label": "sheprd",
                    "cwd": "/repo",
                    "github": {
                      "host": "github.com",
                      "owner": "sheprd-labs",
                      "repo": "sheprd",
                      "branch": "main",
                      "head": "deadbeef",
                      "head_owner": "penso"
                    },
                    "chats": [],
                    "terminals": []
                  }
                ]
              }
            }
        """.trimIndent()
        val event = live.event(raw) as? LiveEvent.HomeEvent
        assertNotNull(event)
        val gh = event!!.home.workspaces.single().github
        assertNotNull(gh)
        assertEquals("sheprd-labs/sheprd", gh!!.fullName)
        assertEquals("deadbeef", gh.head)
        assertEquals("penso", gh.headOwner)
    }
}
