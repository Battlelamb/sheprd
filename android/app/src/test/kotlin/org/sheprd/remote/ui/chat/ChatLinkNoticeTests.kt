package org.sheprd.remote.ui.chat

import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Test
import org.sheprd.remote.data.MachineLinkState

/** What a chat says about the link to its computer. */
class ChatLinkNoticeTests {
    @Test
    fun `an online or outdated computer shows nothing`() {
        assertNull(ChatLinkNotice.of(MachineLinkState.ONLINE, "Studio", null, patient = true))
        assertNull(ChatLinkNotice.of(MachineLinkState.OUTDATED, "Studio", null, patient = true))
        assertNull(ChatLinkNotice.of(null, "Studio", null, patient = true))
    }

    @Test
    fun `connecting waits out the grace period`() {
        assertNull(ChatLinkNotice.of(MachineLinkState.CONNECTING, "Studio", null, patient = false))
        assertEquals(
            ChatLinkNotice.Kind.CONNECTING,
            ChatLinkNotice.of(MachineLinkState.CONNECTING, "Studio", null, patient = true)?.kind,
        )
    }

    @Test
    fun `offline names the computer and keeps its reason`() {
        val notice = ChatLinkNotice.of(MachineLinkState.OFFLINE, "Studio", "Connection refused", patient = false)
        assertEquals("Can't reach Studio", notice?.title)
        assertEquals("Connection refused", notice?.detail)
        val plain = ChatLinkNotice.of(MachineLinkState.OFFLINE, "Studio", " ", patient = false)
        assertEquals("Chat messages can wait on this phone. Retrying…", plain?.detail)
    }

    @Test
    fun `an unpaired computer says so`() {
        assertEquals(ChatLinkNotice.Kind.UNPAIRED, ChatLinkNotice.of(MachineLinkState.REVOKED, "Studio", null, patient = false)?.kind)
    }
}
