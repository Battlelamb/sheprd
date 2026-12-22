package org.sheprd.remote.net

import okhttp3.HttpUrl.Companion.toHttpUrl
import okhttp3.OkHttpClient
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class CommandRetryTests {
    @Test fun guardedAndPlainCommandsAreNeverReplayed() {
        for (path in listOf(
            "chat/core%3At1/command", "chat/core%3At1/command?context_epoch=old",
            "chat/p1/deliveries/1", "v2/workspaces/w/chats", "v2/workspaces/w/changes/git",
            "v2/automations/actions", "v2/chat-moves", "term/core%3At1/keys", "term/core%3At1/paste",
        )) {
            val transport = OkHttpClient.Builder()
            val url = "https://example.test/api/$path".toHttpUrl()
            val request = transport.jsonRequest(url, "POST", "{}", null)
            val client = transport.build()
            assertEquals(url, request.url)
            assertTrue(path, request.body!!.isOneShot())
            assertFalse(path, client.retryOnConnectionFailure)
            assertFalse(path, client.followRedirects)
        }
    }

    @Test fun aQueryCannotChangeThePolicyOfAnUnrelatedRequest() {
        val transport = OkHttpClient.Builder()
        val url = "https://example.test/api/v2/workspaces/w/context?label=/command".toHttpUrl()
        val request = transport.jsonRequest(url, "POST", null, null)
        assertFalse(request.body!!.isOneShot())
        assertTrue(transport.build().retryOnConnectionFailure)
    }
}
