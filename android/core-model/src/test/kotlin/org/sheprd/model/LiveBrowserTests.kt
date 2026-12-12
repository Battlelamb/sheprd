package org.sheprd.model

import org.junit.Assert.*
import org.junit.Test

class LiveBrowserTests {
    @Test fun inputRequiresTheOriginalFrameAndAnIdlePoller() {
        assertTrue(BrowserInput.accepts(7, 7, inFlight = false, queued = false))
        assertFalse(BrowserInput.accepts(7, 7, inFlight = true, queued = false))
        assertFalse(BrowserInput.accepts(7, 8, inFlight = false, queued = false))
        assertFalse(BrowserInput.accepts(7, 7, inFlight = false, queued = true))
        assertFalse(BrowserInput.accepts(0, 0, inFlight = false, queued = false))
    }

    @Test fun olderComputersHaveNoLiveRows() {
        val old = SheprdJson.decodeFromString<Home.Workspace>("""{"id":"w","cwd":"/tmp","label":"Sample"}""")
        assertTrue(old.browsers.isEmpty())
        val row = SheprdJson.decodeFromString<Home.Browser>("""{"tab":"7","title":"Sample","kind":"web","start":"/"}""")
        assertFalse(row.live)
        assertTrue(SheprdJson.decodeFromString<Home.Browser>("""{"tab":"7","title":"Sample","kind":"web","live":true}""").live)
    }

    @Test fun sendsOnlyActionFieldsAndRedactsLogging() {
        val body = BrowserRequest("s","w",7,BrowserAction("tap",x=25,y=70))
        assertEquals("""{"session":"s","workspace":"w","frame":7,"action":{"kind":"tap","x":25,"y":70}}""",
            SheprdJson.encodeToString(BrowserRequest.serializer(),body))
        assertFalse(BrowserAction("insert",text="demo").toString().contains("demo"))
        assertFalse(BrowserReply("ready",jpeg="pixels").toString().contains("pixels"))
        val dialog = SheprdJson.decodeFromString<BrowserReply>("""{"state":"dialog","frame":9,"kind":"confirm","message":"Continue?"}""")
        assertEquals("confirm",dialog.kind)
    }
}
