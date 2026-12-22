package org.sheprd.remote.data

import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.test.runTest
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test
import org.sheprd.remote.net.RemoteStatusException
import org.sheprd.remote.net.UnauthorizedDeviceException
import org.sheprd.terminal.TermSendQueue
import org.sheprd.terminal.TermSent
import java.io.IOException
import java.net.ConnectException
import java.net.SocketTimeoutException

class TermRequestsTests {
    private suspend fun failing(error: Exception) = sendTermInput({ 0 }, { true }, { true }, { }) { throw error }

    @Test
    fun onlyARequestThatNeverLeftMayGoAgain() = runTest {
        assertEquals(TermSent.NotSent("no route"), failing(ConnectException("no route")))
        assertEquals(TermSent.Unknown("timeout"), failing(SocketTimeoutException("timeout")))
        assertEquals(TermSent.Unknown("reset"), failing(IOException("reset")))
        assertEquals(TermSent.Unknown("bad gateway"), failing(RemoteStatusException(502, "bad gateway")))
        assertEquals(TermSent.Unknown("slow"), failing(RemoteStatusException(408, "slow")))
        assertEquals(TermSent.Refused("no pane"), failing(RemoteStatusException(404, "no pane")))
    }

    @Test
    fun withoutASessionNothingLeaves() = runTest {
        var sent = false
        suspend fun connecting(paired: Boolean, error: Exception) =
            sendTermInput({ 0 }, { paired }, { true }, { throw error }) { _: Unit -> sent = true }
        assertTrue(connecting(true, IOException("down")) is TermSent.NotSent)
        assertTrue(connecting(true, CancellationException("link dropped")) is TermSent.NotSent)
        assertTrue(connecting(true, UnauthorizedDeviceException()) is TermSent.Refused)
        assertTrue(connecting(false, IllegalStateException("Unknown computer")) is TermSent.Refused)
        assertFalse(sent)
    }

    @Test
    fun aSessionThatTookTooLongSendsNothing() = runTest {
        var clock = 0L
        var sent = false
        val result = sendTermInput({ clock }, { true }, { true }, { clock = TermSendQueue.EXPIRY_MS + 1 }) { sent = true }
        assertTrue(result is TermSent.NotSent)
        assertFalse(sent)
    }

    @Test
    fun inputNoLongerWantedDoesNotLeave() = runTest {
        var current = true
        var sent = false
        // The link dropped while the session was opening.
        val result = sendTermInput({ 0 }, { true }, { current }, { current = false }) { sent = true }
        assertTrue(result is TermSent.NotSent)
        assertFalse(sent)
    }
}
