package org.sheprd.remote.data

import kotlinx.coroutines.CancellationException
import org.sheprd.remote.net.RemoteStatusException
import org.sheprd.remote.net.UnauthorizedDeviceException
import org.sheprd.terminal.TermSendQueue
import org.sheprd.terminal.TermSent
import java.net.ConnectException
import java.net.NoRouteToHostException
import java.net.UnknownHostException

private const val NOT_TAKEN = "The terminal did not take that."

/**
 * Sends one request of terminal input over the session [connect] gives, and
 * tells whether it may have reached the computer, which decides whether it
 * may be sent again. Nothing is sent once [current] is false or a session
 * took so long that the input went stale.
 */
internal suspend fun <Session> sendTermInput(
    now: () -> Long,
    paired: () -> Boolean,
    current: () -> Boolean,
    connect: suspend () -> Session,
    send: suspend (Session) -> Unit,
): TermSent {
    val asked = now()
    val session = try {
        connect()
    } catch (e: Exception) {
        val reason = e.message ?: "The computer is not reachable."
        // Nothing was typed into the terminal yet; without a pairing it never will be.
        return if (e is UnauthorizedDeviceException || !paired()) TermSent.Refused(reason) else TermSent.NotSent(reason)
    }
    if (now() - asked > TermSendQueue.EXPIRY_MS) return TermSent.NotSent("The computer took too long to answer.")
    if (!current()) return TermSent.NotSent("The connection dropped before this was sent.")
    return try {
        send(session)
        TermSent.Delivered
    } catch (e: CancellationException) {
        throw e
    } catch (e: Exception) {
        val reason = e.message ?: NOT_TAKEN
        when {
            e is RemoteStatusException && e.statusCode in 400..499 && e.statusCode != 408 -> TermSent.Refused(reason)
            // No connection was made, so no request left. Anything later in a request is not certain.
            e is ConnectException || e is NoRouteToHostException || e is UnknownHostException -> TermSent.NotSent(reason)
            else -> TermSent.Unknown(reason)
        }
    }
}
