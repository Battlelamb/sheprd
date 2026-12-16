package org.sheprd.relay

import java.io.Closeable
import java.io.IOException
import java.net.URI
import java.util.Base64
import kotlinx.coroutines.channels.Channel
import kotlinx.coroutines.channels.trySendBlocking
import kotlinx.coroutines.withTimeout
import kotlinx.serialization.json.Json
import kotlinx.serialization.json.jsonObject
import kotlinx.serialization.json.jsonPrimitive
import okhttp3.OkHttpClient
import okhttp3.Request
import okhttp3.Response
import okhttp3.WebSocket
import okhttp3.WebSocketListener
import okio.ByteString
import okio.ByteString.Companion.toByteString

/** A byte stream, not a message protocol. Use one writer and one reader.
 * Authenticate the peer and encrypt application data inside this session. */
class RelaySession private constructor(
    private val socket: WebSocket,
    private val frames: Channel<Frame>,
) : Closeable {
    private sealed interface Frame {
        class Control(val text: String) : Frame
        class Data(val bytes: ByteString) : Frame
    }

    class Refused(val status: String) : IOException("Relay refused the dial")

    /** Existing callers get EOFException at end of stream. */
    suspend fun receive(): ByteArray = receiveOrNull() ?: throw java.io.EOFException()

    suspend fun receiveOrNull(): ByteArray? {
        val result = frames.receiveCatching()
        result.exceptionOrNull()?.let { throw it }
        val frame = result.getOrNull() ?: return null
        if (frame !is Frame.Data) {
            close()
            throw IOException("Expected binary relay data")
        }
        return frame.bytes.toByteArray()
    }

    fun send(data: ByteArray) {
        if (socket.queueSize() + data.size > 1024 * 1024) throw IOException("Send queue full")
        for (i in data.indices step 16384) {
            if (!socket.send(data.toByteString(i, minOf(16384, data.size - i)))) {
                throw IOException("Relay closed")
            }
        }
    }

    override fun close() {
        frames.cancel()
        socket.close(1000, null)
    }

    private suspend fun control(type: String): kotlinx.serialization.json.JsonObject {
        val frame = frames.receive() as? Frame.Control ?: throw IOException("Expected relay control")
        val obj = Json.parseToJsonElement(frame.text).jsonObject
        if (obj["t"]?.jsonPrimitive?.content != type) throw IOException("Unexpected relay control")
        return obj
    }

    companion object {
        private fun decode(text: String): ByteArray {
            require(text.length == 43)
            val bytes = Base64.getUrlDecoder().decode(text)
            require(Base64.getUrlEncoder().withoutPadding().encodeToString(bytes) == text)
            return bytes
        }

        suspend fun dial(
            client: OkHttpClient,
            endpoint: String,
            route: String,
            key: RelayProof.P256KeyPair,
        ): RelaySession {
            val id = decode(route)
            val uri = URI(if ("://" in endpoint) endpoint else "https://$endpoint")
            require(uri.host != null && uri.userInfo == null && uri.query == null && uri.fragment == null)
            val secure = uri.scheme.lowercase() in listOf("https", "wss")
            require(secure || (uri.scheme.lowercase() in listOf("http", "ws") &&
                uri.host.lowercase() in listOf("localhost", "127.0.0.1", "[::1]")))
            val name = RelayProof.proofName(endpoint)
            val scheme = if (secure) "wss" else "ws"
            val request = Request.Builder().url("$scheme://$name/v1/dial/$route").build()
            val frames = Channel<Frame>(16)
            val socket = client.newBuilder().followRedirects(false).build().newWebSocket(request, object : WebSocketListener() {
                override fun onMessage(webSocket: WebSocket, text: String) {
                    if (text.length > 4096 || !frames.trySend(Frame.Control(text)).isSuccess) webSocket.cancel()
                }
                override fun onMessage(webSocket: WebSocket, bytes: ByteString) {
                    if (bytes.size > 65536 || !frames.trySendBlocking(Frame.Data(bytes)).isSuccess) webSocket.cancel()
                }
                override fun onClosing(webSocket: WebSocket, code: Int, reason: String) {
                    if (code == 4000 || code == 1000) frames.close()
                    else frames.close(IOException("Relay closed ($code)"))
                    webSocket.close(1000, null)
                }
                override fun onFailure(webSocket: WebSocket, t: Throwable, response: Response?) {
                    frames.close(t)
                }
            })
            val session = RelaySession(socket, frames)
            try {
                withTimeout(30000) {
                    val challenge = session.control("challenge")
                    require(challenge["version"].toString() == "1")
                    val nonce = decode(challenge.getValue("nonce").jsonPrimitive.content)
                    val proof = RelayProof.dialSigned(name, nonce, id)
                    if (!socket.send(RelayProof.Hello.sign(key, proof).toJsonString())) throw IOException("Relay closed")
                    val status = session.control("status").getValue("status").jsonPrimitive.content
                    if (status != "ok") throw Refused(status)
                }
                return session
            } catch (failure: Throwable) {
                frames.cancel()
                socket.cancel()
                throw failure
            }
        }
    }
}
