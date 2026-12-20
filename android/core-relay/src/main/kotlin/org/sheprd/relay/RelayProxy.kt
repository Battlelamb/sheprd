package org.sheprd.relay

import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.cancel
import kotlinx.coroutines.delay
import kotlinx.coroutines.isActive
import kotlinx.coroutines.launch
import kotlinx.coroutines.withTimeout
import kotlinx.serialization.Serializable
import okhttp3.OkHttpClient
import okhttp3.Request
import okhttp3.Response
import okhttp3.WebSocket
import okhttp3.WebSocketListener
import okio.ByteString
import okio.ByteString.Companion.toByteString
import org.sheprd.model.Base64Url
import org.sheprd.model.SheprdJson
import org.sheprd.tunnel.Tunnel
import java.io.Closeable
import java.net.InetAddress
import java.net.ServerSocket
import java.net.Socket
import java.util.concurrent.ConcurrentHashMap
import java.util.concurrent.TimeUnit
import java.util.concurrent.atomic.AtomicBoolean

/**
 * Local loopback proxy (`https://127.0.0.1:<ephemeralPort>`) that tunnels each TCP connection
 * through a Sheprd WebSocket relay inside an end-to-end `Noise_IKpsk2` + `ML-KEM-768` tunnel.
 *
 * OkHttp connects to `https://127.0.0.1:<port>` with the computer's pinned CA TrustManager,
 * giving full TLS authentication + post-quantum E2E relay transport with zero changes to API callers.
 *
 * When [pairingSecret] is provided, the first accepted connection dials using the one-shot
 * pairing key and pairing tunnel handshake; subsequent connections dial with [dialKey] and
 * [tunnelLocalKey].
 */
class RelayProxy(
    private val relayEndpoint: String,
    private val routeBytes: ByteArray,
    private val listenerIdentity: Tunnel.Identity,
    private val dialKey: RelayProof.P256KeyPair,
    private val tunnelLocalKey: Tunnel.X25519KeyPair,
    private val httpClient: OkHttpClient = sharedRelayHttpClient,
    private val pairingSecret: ByteArray? = null,
) : Closeable {
    private val serverSocket = ServerSocket(0, 8, InetAddress.getByAddress(byteArrayOf(127, 0, 0, 1)))
    private val scope = CoroutineScope(Dispatchers.IO + Job())
    private val clients = ConcurrentHashMap.newKeySet<Socket>()
    private val pairingDialConsumed = AtomicBoolean(pairingSecret == null)

    val port: Int get() = serverSocket.localPort
    val origin: String get() = "https://127.0.0.1:$port"

    init {
        scope.launch { acceptLoop() }
    }

    private fun acceptLoop() {
        while (scope.isActive && !serverSocket.isClosed) {
            val client = try {
                serverSocket.accept()
            } catch (_: Exception) {
                break
            }
            clients.add(client)
            scope.launch { bridgeSocket(client) }.invokeOnCompletion {
                clients.remove(client)
                runCatching { client.close() }
            }
        }
    }

    private class RelayRefusedException(val status: String) : IllegalStateException("Relay refused: $status")

    private class Session(val socket: WebSocket, val transport: Tunnel.Transport) {
        val peerClosed = CompletableDeferred<Unit>()
    }

    private suspend fun openRelaySession(
        sock: Socket,
        secret: ByteArray?,
    ): Session {
        val activeDialKey = if (secret != null) RelayProof.pairingDialKey(secret) else dialKey
        val wsUrl = buildDialUrl(relayEndpoint, routeBytes)
        val proofName = RelayProof.proofName(relayEndpoint)
        val tunnelReady = CompletableDeferred<Session>()
        val frameDecoder = Tunnel.Frame.Decoder()
        var initiator: Tunnel.Initiator? = null

        val listener = object : WebSocketListener() {
            @Volatile private var active: Session? = null

            private fun fail(error: Throwable) {
                tunnelReady.completeExceptionally(error)
                val session = active ?: return // A refused pairing attempt can still retry.
                if (session.peerClosed.completeExceptionally(error)) {
                    // A dropped WebSocket is not authenticated EOF on the loopback stream.
                    runCatching { sock.setSoLinger(true, 0) }
                }
                runCatching { sock.close() }
            }

            override fun onMessage(webSocket: WebSocket, text: String) {
                try {
                    check(initiator == null && !tunnelReady.isCompleted) { "Unexpected relay control message" }
                    val msg = SheprdJson.decodeFromString<RelayControlMessage>(text)
                    when (msg.t) {
                        "challenge" -> {
                            if (msg.version != null && msg.version != PROTOCOL_VERSION) {
                                throw IllegalStateException("Unsupported relay protocol version: ${msg.version}")
                            }
                            val nonce = msg.nonce?.let { Base64Url.decode(it) }
                                ?.takeIf { it.size == RelayProof.NONCE_LENGTH }
                                ?: throw IllegalStateException("Bad relay challenge nonce")
                            val signed = RelayProof.dialSigned(proofName, nonce, routeBytes)
                            webSocket.send(RelayProof.Hello.sign(activeDialKey, signed).toJsonString())
                        }
                        "status" -> {
                            val status = msg.status
                                ?: throw IllegalStateException("Missing relay status")
                            if (status != "ok") {
                                tunnelReady.completeExceptionally(RelayRefusedException(status))
                                webSocket.close(1000, "refused")
                                return
                            }
                            if (secret != null) {
                                pairingDialConsumed.set(true)
                            }
                            val (init, first) = if (secret != null) {
                                Tunnel.Initiator.pairing(
                                    local = tunnelLocalKey,
                                    listenerX25519 = listenerIdentity.x25519,
                                    listenerFingerprint = listenerIdentity.fingerprint,
                                    route = routeBytes,
                                    secret = secret,
                                )
                            } else {
                                Tunnel.Initiator.session(
                                    local = tunnelLocalKey,
                                    listener = listenerIdentity,
                                    route = routeBytes,
                                )
                            }
                            initiator = init
                            webSocket.send(Tunnel.Frame.encode(first).toByteString())
                        }
                        else -> {
                            tunnelReady.completeExceptionally(
                                IllegalStateException("Unexpected relay control message: ${msg.t}"),
                            )
                            webSocket.close(1002, "protocol error")
                        }
                    }
                } catch (e: Exception) {
                    fail(e)
                    webSocket.close(1011, "protocol error")
                }
            }

            override fun onMessage(webSocket: WebSocket, bytes: ByteString) {
                try {
                    if (active?.peerClosed?.isCompleted == true) return
                    frameDecoder.push(bytes.toByteArray())
                    while (true) {
                        val session = active
                        if (session == null) {
                            val init = initiator ?: throw IllegalStateException("Unexpected frame before ok")
                            val answer = frameDecoder.next(Tunnel.ANSWER_LENGTH..Tunnel.ANSWER_LENGTH) ?: break
                            initiator = null
                            val (transport, _) = init.finish(answer)
                            val ready = Session(webSocket, transport)
                            active = ready
                            check(tunnelReady.complete(ready))
                        } else {
                            val frame = frameDecoder.next(Tunnel.Transport.RECORD_LENGTHS) ?: break
                            when (val opened = session.transport.open(frame)) {
                                is Tunnel.Transport.Opened.Data -> {
                                    sock.getOutputStream().write(opened.bytes)
                                    sock.getOutputStream().flush()
                                }
                                Tunnel.Transport.Opened.Closed -> {
                                    sock.shutdownOutput()
                                    session.peerClosed.complete(Unit)
                                    return
                                }
                            }
                        }
                    }
                } catch (e: Exception) {
                    fail(e)
                    webSocket.close(1011, "tunnel error")
                }
            }

            override fun onFailure(webSocket: WebSocket, t: Throwable, response: Response?) {
                fail(t)
            }

            override fun onClosing(webSocket: WebSocket, code: Int, reason: String) {
                fail(IllegalStateException("Relay closed ($code)"))
                webSocket.close(1000, "done")
            }
        }

        val ws = httpClient.newWebSocket(Request.Builder().url(wsUrl).build(), listener)
        return try {
            withTimeout(15_000L) { tunnelReady.await() }
        } catch (e: Exception) {
            ws.cancel()
            throw e
        }
    }

    private suspend fun bridgeSocket(socket: Socket) {
        socket.use { sock ->
            sock.tcpNoDelay = true
            val usePairing = pairingSecret != null && !pairingDialConsumed.get()
            val maxAttempts = if (usePairing) PAIRING_OFFLINE_RETRIES else 1
            var session: Session? = null
            for (attempt in 0 until maxAttempts) {
                val secret = if (pairingSecret != null && !pairingDialConsumed.get()) pairingSecret else null
                try {
                    session = openRelaySession(sock, secret)
                    break
                } catch (e: RelayRefusedException) {
                    if (secret != null && e.status == "offline" && attempt + 1 < maxAttempts && scope.isActive && !sock.isClosed) {
                        delay(PAIRING_RETRY_DELAY_MS)
                        continue
                    }
                    return
                } catch (_: Exception) {
                    return
                }
            }
            val ready = session ?: return
            val ws = ready.socket
            val transport = ready.transport
            try {
                val buf = ByteArray(Tunnel.Transport.MAX_DATA)
                val input = sock.getInputStream()
                while (scope.isActive && !sock.isClosed) {
                    val read = input.read(buf)
                    if (read < 0) {
                        // EOF ends only our writes. Keep forwarding the reply until peer close.
                        check(ws.send(Tunnel.Frame.encode(transport.sealClose()).toByteString()))
                        ready.peerClosed.await()
                        ws.close(1000, "done")
                        return
                    }
                    val record = transport.seal(buf.copyOf(read))
                    check(ws.send(Tunnel.Frame.encode(record).toByteString()))
                }
                ws.cancel()
            } catch (_: Exception) {
                ws.cancel()
                runCatching { sock.setSoLinger(true, 0) }
            }
        }
    }

    override fun close() {
        scope.cancel()
        try { serverSocket.close() } catch (_: Exception) {}
        // Cancellation alone cannot wake a blocking read after the peer half-closes.
        clients.forEach { runCatching { it.close() } }
    }

    @Serializable
    private data class RelayControlMessage(
        val t: String? = null,
        val nonce: String? = null,
        val version: Int? = null,
        val status: String? = null,
    )

    companion object {
        private const val PROTOCOL_VERSION = 1
        private const val PAIRING_OFFLINE_RETRIES = 20
        private const val PAIRING_RETRY_DELAY_MS = 250L

        fun buildDialUrl(endpoint: String, routeBytes: ByteArray): String {
            val trimmed = endpoint.trim().trimEnd('/')
            val base = when {
                trimmed.startsWith("https://", ignoreCase = true) -> "wss://" + trimmed.substring("https://".length)
                trimmed.startsWith("http://", ignoreCase = true) -> "ws://" + trimmed.substring("http://".length)
                trimmed.startsWith("wss://", ignoreCase = true) || trimmed.startsWith("ws://", ignoreCase = true) -> trimmed
                else -> "wss://$trimmed"
            }
            return "$base/v1/dial/${Base64Url.encode(routeBytes)}"
        }

        private val sharedRelayHttpClient: OkHttpClient by lazy {
            OkHttpClient.Builder()
                .connectTimeout(8, TimeUnit.SECONDS)
                .readTimeout(0, TimeUnit.SECONDS)
                .pingInterval(15, TimeUnit.SECONDS)
                .build()
        }
    }
}
