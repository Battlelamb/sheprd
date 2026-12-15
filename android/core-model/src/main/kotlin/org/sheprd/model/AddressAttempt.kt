package org.sheprd.model

import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.Job
import kotlinx.coroutines.channels.Channel
import kotlinx.coroutines.coroutineScope
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
import java.io.EOFException
import java.io.InterruptedIOException
import java.net.ConnectException
import java.net.NoRouteToHostException
import java.net.SocketException
import java.net.SocketTimeoutException
import java.net.UnknownHostException
import java.security.cert.CertificateException
import javax.net.ssl.SSLException

/**
 * How one address fared in a link's latest dial, so the computer's page can
 * say which address the phone is trying and why the others failed.
 */
sealed interface AddressAttempt {
    /** Its turn in the dial has come or is about to. */
    data object Trying : AddressAttempt

    /** It answered as this computer. */
    data object Answered : AddressAttempt

    /** It did not, in a few words. */
    data class Failed(val reason: String) : AddressAttempt

    companion object {
        const val ANOTHER_COMPUTER = "Another computer answered"

        /** The failure in a few words, for a row on the computer's page. */
        fun reason(error: Throwable): String {
            val chain = generateSequence(error) { it.cause }.take(MAX_CAUSES).toList()
            if (chain.any { it is FingerprintMismatchException }) return ANOTHER_COMPUTER
            if (chain.any { it.message.orEmpty().let { m -> "ENETUNREACH" in m || "Network is unreachable" in m } }) {
                return "No network"
            }
            return chain.firstNotNullOfOrNull(::shortReason)
                ?: error.message?.takeIf { it.isNotBlank() }
                ?: error.javaClass.simpleName
        }

        private fun shortReason(error: Throwable): String? = when {
            error is SocketTimeoutException -> "Timed out"
            // OkHttp's call timeout.
            error is InterruptedIOException && error.message == "timeout" -> "Timed out"
            error is UnknownHostException -> "Name not found"
            error is ConnectException || error is NoRouteToHostException -> "Refused"
            error is SSLException || error is CertificateException -> "Certificate refused"
            error is EOFException || error is SocketException -> "Connection lost"
            "unexpected end of stream" in error.message.orEmpty() -> "Connection lost"
            else -> null
        }

        private const val MAX_CAUSES = 8
    }
}

/** The pinned certificate did not match: some other computer holds that address. */
class FingerprintMismatchException(message: String) : CertificateException(message)

/** Each address's latest attempt for one computer, keyed by origin or [RELAY]. */
data class AddressAttempts(val byKey: Map<String, AddressAttempt> = emptyMap()) {
    operator fun get(key: String): AddressAttempt? = byKey[key]

    /** A new dial: every candidate is trying, and older reports are gone. */
    fun race(keys: Collection<String>): AddressAttempts =
        AddressAttempts(keys.associateWith { AddressAttempt.Trying })

    /** Applies one report; the same value when nothing changed. */
    fun record(key: String, attempt: AddressAttempt): AddressAttempts =
        if (byKey[key] == attempt) this else AddressAttempts(byKey + (key to attempt))

    /** Once the link is up, the addresses still trying were never needed, so they say nothing. */
    fun settle(): AddressAttempts =
        if (byKey.values.none { it == AddressAttempt.Trying }) this
        else AddressAttempts(byKey.filterValues { it != AddressAttempt.Trying })

    companion object {
        /** The key the relay route reports under, whichever relay proxy carried it. */
        const val RELAY = "relay"
    }
}

/**
 * Every computer's address attempts, apart from the machines list so a retry
 * does not recompose the workspace lists. Writes only when a value changes.
 */
class LinkAttempts {
    private val _state = MutableStateFlow<Map<String, AddressAttempts>>(emptyMap())
    val state: StateFlow<Map<String, AddressAttempts>> = _state.asStateFlow()

    fun update(device: String, transform: (AddressAttempts) -> AddressAttempts) {
        _state.update { all ->
            val before = all[device] ?: AddressAttempts()
            val after = transform(before)
            if (after == before) all else all + (device to after)
        }
    }

    fun forget(device: String) {
        _state.update { if (device in it) it - device else it }
    }
}

/**
 * Opens [candidates] (report key to origin) in order until one answers,
 * reporting each attempt through [update]. A failure [isFinal] accepts stops
 * the dial; a cancelled dial reports nothing more.
 */
suspend fun <T> dialInOrder(
    candidates: List<Pair<String, String>>,
    update: ((AddressAttempts) -> AddressAttempts) -> Unit,
    isFinal: (Exception) -> Boolean = { false },
    open: suspend (origin: String) -> T,
): T {
    update { it.race(candidates.map { (key, _) -> key }) }
    var lastError: Exception = IllegalStateException("Computer is offline")
    for ((key, origin) in candidates) {
        // Relay proxies share one key, so the next one says it is trying again.
        update { it.record(key, AddressAttempt.Trying) }
        try {
            val opened = open(origin)
            update { it.record(key, AddressAttempt.Answered) }
            return opened
        } catch (e: CancellationException) {
            throw e
        } catch (e: Exception) {
            update { it.record(key, AddressAttempt.Failed(AddressAttempt.reason(e))) }
            if (isFinal(e)) throw e
            lastError = e
        }
    }
    throw lastError
}

private sealed interface RaceEvent<out T> {
    data class Opened<T>(val key: String, val value: T) : RaceEvent<T>
    data class Failed(val key: String, val error: Exception, val final: Boolean) : RaceEvent<Nothing>
    data class Cancelled(val error: CancellationException) : RaceEvent<Nothing>
    data class Waited(val gen: Int) : RaceEvent<Nothing>
}

/**
 * Opens [candidates] (report key to origin) in order without waiting on a silent
 * address: the next starts as soon as the one before fails, or after [staggerMs]
 * if it has done neither. The first to answer wins and the rest are cancelled.
 * A failure [isFinal] accepts stops the race immediately; a cancelled race
 * reports nothing more.
 */
suspend fun <T> dialRace(
    candidates: List<Pair<String, String>>,
    update: ((AddressAttempts) -> AddressAttempts) -> Unit,
    staggerMs: Long = 200L,
    isFinal: (Exception) -> Boolean = { false },
    open: suspend (origin: String) -> T,
): T {
    update { it.race(candidates.map { (key, _) -> key }) }
    if (candidates.isEmpty()) throw IllegalStateException("Computer is offline")
    return coroutineScope {
        val events = Channel<RaceEvent<T>>(Channel.UNLIMITED)
        val workers = mutableListOf<Job>()
        val activeByKey = mutableMapOf<String, Int>()
        var nextIndex = 0
        var running = 0
        var timerJob: Job? = null
        var timerGen = 0
        var lastError: Exception = IllegalStateException("Computer is offline")

        fun cancelPending() {
            timerJob?.cancel()
            timerJob = null
            workers.forEach { it.cancel() }
            workers.clear()
        }

        fun startNext(): Boolean {
            if (nextIndex >= candidates.size) return false
            val (key, origin) = candidates[nextIndex++]
            running += 1
            activeByKey[key] = (activeByKey[key] ?: 0) + 1
            update { it.record(key, AddressAttempt.Trying) }
            workers += launch {
                try {
                    val opened = open(origin)
                    events.trySend(RaceEvent.Opened(key, opened))
                } catch (e: CancellationException) {
                    events.trySend(RaceEvent.Cancelled(e))
                    throw e
                } catch (e: Exception) {
                    events.trySend(RaceEvent.Failed(key, e, isFinal(e)))
                }
            }
            timerJob?.cancel()
            timerJob = null
            if (nextIndex < candidates.size) {
                val gen = ++timerGen
                timerJob = launch {
                    delay(staggerMs)
                    events.trySend(RaceEvent.Waited(gen))
                }
            }
            return true
        }

        try {
            startNext()
            while (running > 0) {
                when (val event = events.receive()) {
                    is RaceEvent.Opened -> {
                        update { it.record(event.key, AddressAttempt.Answered) }
                        cancelPending()
                        return@coroutineScope event.value
                    }
                    is RaceEvent.Cancelled -> {
                        cancelPending()
                        throw event.error
                    }
                    is RaceEvent.Failed -> {
                        running -= 1
                        val remaining = (activeByKey[event.key] ?: 1) - 1
                        if (remaining <= 0) activeByKey.remove(event.key) else activeByKey[event.key] = remaining
                        if (event.final) {
                            update { it.record(event.key, AddressAttempt.Failed(AddressAttempt.reason(event.error))) }
                            cancelPending()
                            throw event.error
                        }
                        if (remaining <= 0) {
                            update { it.record(event.key, AddressAttempt.Failed(AddressAttempt.reason(event.error))) }
                        }
                        lastError = event.error
                        if (running == 0) {
                            timerJob?.cancel()
                            timerJob = null
                            startNext()
                        }
                    }
                    is RaceEvent.Waited -> {
                        if (event.gen == timerGen) startNext()
                    }
                }
            }
            cancelPending()
            throw lastError
        } finally {
            cancelPending()
            events.close()
        }
    }
}

/**
 * Wait before the next reconnect attempt. A link that stayed open for at least
 * [SETTLED_OPEN_MS] reconnects immediately on its first drop; repeated failures
 * or brief connections back off from 500 ms up to 30 s.
 */
fun reconnectDelayMs(attempt: Int, hadOpen: Boolean, openDurationMs: Long): Long {
    if (hadOpen && openDurationMs >= SETTLED_OPEN_MS) return 0L
    val step = attempt.coerceAtLeast(0).coerceAtMost(RECONNECT_BACKOFF_MS.lastIndex)
    return RECONNECT_BACKOFF_MS[step]
}

/**
 * Computes `(waitMs, nextAttempt)` after a link attempt finishes. Resets the
 * backoff counter only after a connection stays open for at least [SETTLED_OPEN_MS],
 * so repeated short-lived connections also back off.
 */
fun nextReconnectState(attempt: Int, hadOpen: Boolean, openDurationMs: Long): Pair<Long, Int> {
    if (hadOpen && openDurationMs >= SETTLED_OPEN_MS) return 0L to 0
    val waitMs = reconnectDelayMs(attempt, hadOpen = false, openDurationMs = 0L)
    val nextAttempt = (attempt.coerceAtLeast(0) + 1).coerceAtMost(RECONNECT_BACKOFF_MS.lastIndex)
    return waitMs to nextAttempt
}

private const val SETTLED_OPEN_MS = 2_000L
private val RECONNECT_BACKOFF_MS = longArrayOf(
    500L, 1_000L, 1_500L, 2_250L, 3_500L, 5_000L, 8_000L, 12_000L, 20_000L, 30_000L,
)
