package org.sheprd.relay

import java.io.File
import java.util.Base64
import kotlinx.coroutines.runBlocking
import kotlinx.coroutines.withTimeout
import kotlinx.serialization.json.Json
import kotlinx.serialization.json.jsonObject
import kotlinx.serialization.json.jsonPrimitive
import okhttp3.OkHttpClient
import org.junit.Assert.assertArrayEquals
import org.junit.Assert.assertEquals
import org.junit.Assume.assumeNotNull
import org.junit.Test

class RelayTest {
    @Test fun proofMatchesRust() {
        val v = Json.parseToJsonElement(File("../vectors/websocket.json").readText()).jsonObject
        fun field(key: String) = v.getValue(key).jsonPrimitive.content
        val route = v.getValue("listener").jsonObject.getValue("route_text").jsonPrimitive.content
        val decode = Base64.getUrlDecoder()
        val proof = RelayProof.dialSigned(field("proof_name"), decode.decode(field("nonce_text")), decode.decode(route))
        assertEquals(field("dial_signed"), java.util.HexFormat.of().formatHex(proof))
    }

    @Test(timeout = 30000) fun rustPeer() {
        val fixture = System.getenv("RELAY_FIXTURE")
        assumeNotNull(fixture)
        val key = RelayProof.P256KeyPair.generate()
        val publicKey = Base64.getUrlEncoder().withoutPadding().encodeToString(key.compressedPublicBytes)
        val process = ProcessBuilder(fixture, publicKey, "close").redirectError(ProcessBuilder.Redirect.INHERIT).start()
        val client = OkHttpClient()
        try {
            val (endpoint, route) = process.inputStream.bufferedReader().readLine().split(' ')
            runBlocking {
                withTimeout(20000) {
                    RelaySession.dial(client, endpoint, route, key).use { session ->
                        val message = "test".toByteArray()
                        session.send(RelayFraming.encode(message))
                        val frames = RelayFraming.Deframer(1024)
                        var reply: ByteArray? = null
                        while (reply == null) reply = frames.push(session.receive())
                        assertArrayEquals(message, reply)
                        org.junit.Assert.assertNull(session.receiveOrNull())
                    }
                }
            }
        } finally {
            process.destroyForcibly()
            client.dispatcher.executorService.shutdown()
            client.connectionPool.evictAll()
        }
    }
}
