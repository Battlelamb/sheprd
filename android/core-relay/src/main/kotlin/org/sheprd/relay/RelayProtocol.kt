package org.sheprd.relay

import kotlinx.serialization.Serializable
import kotlinx.serialization.json.Json
import org.bouncycastle.crypto.digests.SHA256Digest
import org.bouncycastle.crypto.ec.CustomNamedCurves
import org.bouncycastle.crypto.params.ECDomainParameters
import org.bouncycastle.crypto.params.ECPrivateKeyParameters
import org.bouncycastle.crypto.signers.ECDSASigner
import org.bouncycastle.crypto.signers.HMacDSAKCalculator
import org.bouncycastle.util.BigIntegers
import java.math.BigInteger
import java.net.URI
import java.security.MessageDigest
import java.security.SecureRandom
import java.util.Base64

/**
 * Sheprd relay client protocol (`crates/sheprd-relay/PROTOCOL.md`):
 * P-256 listen/dial proofs, pairing dial key derivation, framing, and saved relay list.
 */
object RelayProof {
    private val base64 = Base64.getUrlEncoder().withoutPadding()
    val LISTEN_CONTEXT: ByteArray = "sheprd-relay/listen/v1\u0000".toByteArray(Charsets.UTF_8)
    val DIAL_CONTEXT: ByteArray = "sheprd-relay/dial/v1\u0000".toByteArray(Charsets.UTF_8)
    val PAIRING_DIAL_CONTEXT: ByteArray = "sheprd-relay/pairing-dial/v1\u0000".toByteArray(Charsets.UTF_8)
    const val NONCE_LENGTH = 32
    const val MAX_NAME_LENGTH = 255

    private val CURVE = CustomNamedCurves.getByName("secp256r1")
    private val DOMAIN = ECDomainParameters(CURVE.curve, CURVE.g, CURVE.n, CURVE.h)

    class P256KeyPair private constructor(val scalar: BigInteger) {
        val privateBytes: ByteArray get() = BigIntegers.asUnsignedByteArray(32, scalar)
        val compressedPublicBytes: ByteArray by lazy {
            DOMAIN.g.multiply(scalar).normalize().getEncoded(true)
        }
        val route: ByteArray by lazy { sha256(compressedPublicBytes) }
        val routeText: String get() = base64.encodeToString(route)

        /** Deterministic RFC 6979 ECDSA P-256 SHA-256 signature as 64-byte IEEE P1363 `r || s`. */
        fun signP1363(message: ByteArray): ByteArray {
            val digest = sha256(message)
            val signer = ECDSASigner(HMacDSAKCalculator(SHA256Digest()))
            signer.init(true, ECPrivateKeyParameters(scalar, DOMAIN))
            val (r, sRaw) = signer.generateSignature(digest)
            val halfN = DOMAIN.n.shiftRight(1)
            val s = if (sRaw > halfN) DOMAIN.n.subtract(sRaw) else sRaw
            return BigIntegers.asUnsignedByteArray(32, r) + BigIntegers.asUnsignedByteArray(32, s)
        }

        companion object {
            fun generate(random: SecureRandom = SecureRandom()): P256KeyPair {
                var d: BigInteger
                do {
                    d = BigInteger(1, ByteArray(32).also { random.nextBytes(it) })
                } while (d < BigInteger.ONE || d >= DOMAIN.n)
                return P256KeyPair(d)
            }

            fun fromRaw(raw32: ByteArray): P256KeyPair? {
                if (raw32.size != 32) return null
                val d = BigInteger(1, raw32)
                return if (d >= BigInteger.ONE && d < DOMAIN.n) P256KeyPair(d) else null
            }
        }
    }

    fun listenSigned(name: String, nonce: ByteArray): ByteArray =
        signed(LISTEN_CONTEXT, name, nonce, ByteArray(0))

    fun dialSigned(name: String, nonce: ByteArray, route: ByteArray): ByteArray =
        signed(DIAL_CONTEXT, name, nonce, route)

    private fun signed(context: ByteArray, name: String, nonce: ByteArray, extra: ByteArray): ByteArray {
        val nameBytes = name.toByteArray(Charsets.UTF_8).let {
            if (it.size > MAX_NAME_LENGTH) it.copyOf(MAX_NAME_LENGTH) else it
        }
        return context + nameBytes + byteArrayOf(0) + nonce + extra
    }

    fun pairingDialKey(secret: ByteArray): P256KeyPair {
        var counter = 0
        while (counter < 256) {
            val digest = sha256(PAIRING_DIAL_CONTEXT + secret + byteArrayOf(counter.toByte()))
            P256KeyPair.fromRaw(digest)?.let { return it }
            counter++
        }
        error("Exhausted pairing dial key counter")
    }

    fun proofName(endpointUrl: String): String {
        val trimmed = endpointUrl.trim()
        val withScheme = if ("://" in trimmed) trimmed else "https://$trimmed"
        val uri = URI(withScheme)
        val scheme = uri.scheme?.lowercase().orEmpty()
        val secure = scheme == "https" || scheme == "wss"
        val defaultPort = if (secure) 443 else 80
        val rawHost = uri.host?.lowercase().orEmpty()
        val host = if (":" in rawHost && !rawHost.startsWith("[")) "[$rawHost]" else rawHost
        val port = uri.port
        val authority = if (port != -1 && port != defaultPort) "$host:$port" else host
        val prefix = uri.rawPath.orEmpty().trimEnd('/')
        return authority + prefix
    }

    @Serializable
    data class Hello(
        val key: String,
        val signature: String,
        val token: String? = null,
    ) {
        fun toJsonString(): String = Json.encodeToString(serializer(), this)

        companion object {
            fun sign(keyPair: P256KeyPair, signedBytes: ByteArray, token: String? = null): Hello = Hello(
                key = base64.encodeToString(keyPair.compressedPublicBytes),
                signature = base64.encodeToString(keyPair.signP1363(signedBytes)),
                token = token,
            )
        }
    }

    private fun sha256(data: ByteArray): ByteArray = MessageDigest.getInstance("SHA-256").digest(data)
}

/** Optional u16 big-endian session framing matching `crates/sheprd-relay/vectors/framing.json`. */
object RelayFraming {
    const val PREFIX_LENGTH = 2
    const val MAX_MESSAGE = 65_535

    sealed class Error(message: String) : Exception(message) {
        class TooLong(val length: Int) : Error("Message too long: $length")
        class OverCap(val cap: Int, val length: Int) : Error("Message $length exceeds cap $cap")
    }

    fun encode(message: ByteArray): ByteArray {
        if (message.size > MAX_MESSAGE) throw Error.TooLong(message.size)
        val out = ByteArray(PREFIX_LENGTH + message.size)
        out[0] = ((message.size shr 8) and 0xFF).toByte()
        out[1] = (message.size and 0xFF).toByte()
        message.copyInto(out, PREFIX_LENGTH)
        return out
    }

    class Deframer(cap: Int = MAX_MESSAGE) {
        val cap: Int = cap.coerceIn(0, MAX_MESSAGE)
        private var buffer = ByteArray(0)
        private var start = 0

        val buffered: Int get() = buffer.size - start

        fun push(bytes: ByteArray): ByteArray? {
            if (start > 0) {
                buffer = buffer.copyOfRange(start, buffer.size)
                start = 0
            }
            buffer += bytes
            return next()
        }

        fun next(): ByteArray? {
            if (buffered < PREFIX_LENGTH) return null
            val len = ((buffer[start].toInt() and 0xFF) shl 8) or (buffer[start + 1].toInt() and 0xFF)
            if (len > cap) throw Error.OverCap(cap, len)
            if (buffered < PREFIX_LENGTH + len) return null
            val msg = buffer.copyOfRange(start + PREFIX_LENGTH, start + PREFIX_LENGTH + len)
            start += PREFIX_LENGTH + len
            if (start == buffer.size) {
                buffer = ByteArray(0)
                start = 0
            }
            return msg
        }
    }
}

/** Saved relay endpoint descriptor (`sheprd.org/relays.json` or custom user relay). */
@Serializable
data class SavedRelay(
    val endpoint: String,
    val name: String = "",
    val region: String = "",
    val enabled: Boolean = true,
    val quicPin: String? = null,
)
