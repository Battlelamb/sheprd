package org.sheprd.fleetlog

import kotlinx.serialization.SerialName
import kotlinx.serialization.Serializable
import kotlinx.serialization.encodeToString
import kotlinx.serialization.json.JsonElement
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.JsonPrimitive
import kotlinx.serialization.json.booleanOrNull
import kotlinx.serialization.json.buildJsonObject
import kotlinx.serialization.json.contentOrNull
import kotlinx.serialization.json.decodeFromJsonElement
import kotlinx.serialization.json.encodeToJsonElement
import kotlinx.serialization.json.jsonObject
import kotlinx.serialization.json.jsonPrimitive
import kotlinx.serialization.json.put
import org.sheprd.model.SheprdJson
import java.io.ByteArrayOutputStream

/** Structured error returned by `crates/sheprd-ssh` via `sheprd-fleet-ffi`. */
class SshInstallerException(
    val code: String,
    override val message: String,
) : Exception(message)

@Serializable
data class SshTarget(
    val user: String,
    val host: String,
    val port: Int = 22,
) {
    /** Canonical `host` or `host:port` key used for TOFU known-hosts pinning. */
    val hostKeyId: String
        get() {
            val lower = host.lowercase()
            return when {
                port == 22 -> lower
                lower.contains(':') -> "[$lower]:$port"
                else -> "$lower:$port"
            }
        }

    /** Human-readable `user@host` (with `:port` when non-default). */
    val displaySpec: String
        get() = when {
            port == 22 -> "$user@$host"
            host.contains(':') -> "$user@[$host]:$port"
            else -> "$user@$host:$port"
        }

    companion object {
        private val forbiddenHostChars = setOf('/', '\\', '\'', '"', '`', '$', '&', ';', '|', '<', '>')

        fun parse(raw: String, fallbackUser: String? = null): SshTarget {
            var body = raw.trim()
            if (body.isEmpty()) {
                throw SshInstallerException("invalid_target", "Enter a host address.")
            }
            if (body.startsWith("ssh://")) body = body.removePrefix("ssh://")
            body = body.trimEnd('/')

            val at = body.lastIndexOf('@')
            val userPart: String
            val hostPort: String
            if (at >= 0) {
                userPart = body.substring(0, at).trim()
                hostPort = body.substring(at + 1).trim()
            } else {
                userPart = fallbackUser?.trim().orEmpty()
                hostPort = body
            }

            val (host, port) = splitHostPort(hostPort)
            if (userPart.isEmpty() || userPart.length > 128 || userPart.startsWith('-')) {
                throw SshInstallerException("invalid_target", "Enter an SSH username (e.g. user@host).")
            }
            if (host.isEmpty() || host.length > 253 || host.startsWith('-')) {
                throw SshInstallerException("invalid_target", "Enter a valid hostname or IP address.")
            }
            if (userPart.any { it.isISOControl() || it.isWhitespace() || it == '@' || it in forbiddenHostChars } ||
                host.any { it.isISOControl() || it.isWhitespace() || it in forbiddenHostChars }
            ) {
                throw SshInstallerException("invalid_target", "Target contains unsupported characters.")
            }
            return SshTarget(user = userPart, host = host, port = port)
        }

        private fun splitHostPort(input: String): Pair<String, Int> {
            if (input.startsWith('[')) {
                val close = input.indexOf(']')
                if (close < 0) throw SshInstallerException("invalid_target", "Unclosed IPv6 bracket.")
                val host = input.substring(1, close)
                val tail = input.substring(close + 1)
                if (tail.isEmpty()) return host to 22
                if (!tail.startsWith(':')) {
                    throw SshInstallerException("invalid_target", "Expected :port after IPv6 address.")
                }
                val port = tail.substring(1).toIntOrNull()
                    ?.takeIf { it in 1..65535 }
                    ?: throw SshInstallerException("invalid_target", "Invalid SSH port.")
                return host to port
            }
            val colons = input.count { it == ':' }
            if (colons > 1) return input to 22
            if (colons == 1) {
                val idx = input.lastIndexOf(':')
                val host = input.substring(0, idx)
                val portStr = input.substring(idx + 1)
                val port = portStr.toIntOrNull()
                    ?.takeIf { it in 1..65535 }
                    ?: throw SshInstallerException("invalid_target", "Invalid SSH port '$portStr'.")
                return host to port
            }
            return input to 22
        }
    }
}

@Serializable
data class SshHostKeyInfo(
    val algorithm: String,
    @SerialName("fingerprint_sha256") val fingerprintSha256: String,
    @SerialName("public_key_openssh") val publicKeyOpenssh: String = "",
)

@Serializable
data class SshGeneratedKeyPair(
    val algorithm: String,
    @SerialName("private_key_openssh") val privateKeyOpenssh: String,
    @SerialName("public_key_openssh") val publicKeyOpenssh: String,
    @SerialName("fingerprint_sha256") val fingerprintSha256: String,
)

@Serializable
data class SshInspectedKey(
    val algorithm: String,
    @SerialName("public_key_openssh") val publicKeyOpenssh: String,
    @SerialName("fingerprint_sha256") val fingerprintSha256: String,
)

sealed class SshAuthMethod {
    data class PrivateKey(val privateKey: String, val passphrase: String? = null) : SshAuthMethod()
    data class Password(val password: String) : SshAuthMethod()

    fun toJson(): JsonObject = when (this) {
        is PrivateKey -> buildJsonObject {
            put("kind", "private_key")
            put("private_key", privateKey)
            if (!passphrase.isNullOrEmpty()) put("passphrase", passphrase)
        }
        is Password -> buildJsonObject {
            put("kind", "password")
            put("password", password)
        }
    }
}

@Serializable
data class SshPhoneEnrollment(
    val name: String,
    @SerialName("public_key") val publicKey: String,
)

@Serializable
data class SshRelayConfigEntry(
    val endpoint: String,
    val name: String? = null,
    val pin: String? = null,
)

data class SshInstallRequest(
    val target: SshTarget,
    val auth: SshAuthMethod,
    val expectedHostKey: String,
    val phone: SshPhoneEnrollment,
    val agents: List<String>,
    val relays: List<SshRelayConfigEntry>,
    val enableRelays: Boolean,
) {
    fun toJson(): JsonObject = buildJsonObject {
        put("target", SheprdJson.encodeToJsonElement(target))
        put("auth", auth.toJson())
        put("expected_host_key", expectedHostKey)
        put("phone", SheprdJson.encodeToJsonElement(phone))
        put("agents", SheprdJson.encodeToJsonElement(agents))
        put("relays", SheprdJson.encodeToJsonElement(relays))
        put("enable_relays", enableRelays)
    }
}

@Serializable
enum class SshInstallPhase {
    @SerialName("connecting") CONNECTING,
    @SerialName("preflight") PREFLIGHT,
    @SerialName("installing") INSTALLING,
    @SerialName("enrolling") ENROLLING,
    @SerialName("awaiting_relay_signature") AWAITING_RELAY_SIGNATURE,
    @SerialName("done") DONE,
    @SerialName("failed") FAILED,
    @SerialName("cancelled") CANCELLED,
}

@Serializable
enum class SshStepState {
    @SerialName("pending") PENDING,
    @SerialName("running") RUNNING,
    @SerialName("done") DONE,
    @SerialName("skipped") SKIPPED,
    @SerialName("failed") FAILED,
}

@Serializable
data class SshInstallStep(
    val id: String,
    val label: String,
    val state: SshStepState,
)

@Serializable
data class SshPreflightInfo(
    val os: String,
    val arch: String,
    @SerialName("os_pretty") val osPretty: String,
    val hostname: String,
    val user: String,
    @SerialName("has_core") val hasCore: Boolean = false,
    @SerialName("has_daemon") val hasDaemon: Boolean = false,
    @SerialName("has_app") val hasApp: Boolean = false,
    @SerialName("existing_agents") val existingAgents: List<String> = emptyList(),
)

@Serializable
data class SshEnrolledHost(
    val device: String,
    val computer: String,
    val fingerprint: String,
    val origins: List<String> = emptyList(),
)

@Serializable
data class SshRelayEnrollResult(
    val identity: String,
    val route: String,
    val relays: List<String> = emptyList(),
    val pins: Map<String, String> = emptyMap(),
)

@Serializable
data class SshInstallSnapshot(
    @SerialName("job_id") val jobId: String,
    val phase: SshInstallPhase,
    val message: String,
    val steps: List<SshInstallStep> = emptyList(),
    val preflight: SshPreflightInfo? = null,
    @SerialName("log_tail") val logTail: List<String> = emptyList(),
    val enrolled: SshEnrolledHost? = null,
    @SerialName("relay_info") val relayInfo: SshRelayEnrollResult? = null,
    val error: String? = null,
    @SerialName("error_code") val errorCode: String? = null,
) {
    val progress: Float
        get() {
            if (steps.isEmpty()) return 0.1f
            val done = steps.count { it.state == SshStepState.DONE || it.state == SshStepState.SKIPPED }
            val running = steps.count { it.state == SshStepState.RUNNING }
            return ((done + running * 0.4f) / steps.size).coerceIn(0.05f, 1f)
        }
}

/**
 * Computes the exact byte payload signed by `DeviceKey` for `sheprd-remote-control relay-enroll`
 * (`crates/sheprd-remote-control/src/control/host_relay.rs`).
 */
object SshHostRelaySigning {
    private val PREFIX = "sheprd-host-relay-v1".toByteArray(Charsets.UTF_8)

    fun message(
        fingerprintHex: String,
        device: String,
        dial: String,
        tunnel: String,
        signedMs: Long,
    ): ByteArray? {
        val fpBytes = parseFingerprintBytes(fingerprintHex) ?: return null
        val out = ByteArrayOutputStream(256)
        out.write(PREFIX)
        out.write(fpBytes)
        for (text in listOf(device, dial, tunnel)) {
            val bytes = text.toByteArray(Charsets.UTF_8)
            if (bytes.size > 0xFFFF) return null
            out.write((bytes.size ushr 8) and 0xFF)
            out.write(bytes.size and 0xFF)
            out.write(bytes)
        }
        for (shift in 56 downTo 0 step 8) {
            out.write(((signedMs ushr shift) and 0xFFL).toInt())
        }
        return out.toByteArray()
    }

    fun requestJson(
        fingerprint: String,
        device: String,
        dial: String,
        tunnel: String,
        signedMs: Long,
        signature: String,
    ): String = buildJsonObject {
        put("fingerprint", fingerprint)
        put("device", device)
        put(
            "keys",
            buildJsonObject {
                put("dial", dial)
                put("tunnel", tunnel)
            },
        )
        put("signed_ms", signedMs)
        put("signature", signature)
    }.toString()

    private fun parseFingerprintBytes(raw: String): ByteArray? {
        val hex = raw.filter { it != ':' }
        if (hex.length != 64) return null
        val bytes = ByteArray(32)
        for (i in 0 until 32) {
            val byte = hex.substring(i * 2, i * 2 + 2).toIntOrNull(16) ?: return null
            bytes[i] = byte.toByte()
        }
        return bytes
    }
}

/** Kotlin/JNI client for `crates/sheprd-ssh` via `FleetLogNative.call`. */
class SshInstallerBridge(
    private val nativeCall: (String) -> String = FleetLogNative::call,
) {
    fun generateKey(comment: String): SshGeneratedKeyPair {
        val req = buildJsonObject {
            put("call", "ssh_generate_key")
            put("comment", comment)
        }
        return decodeOk(invoke(req))
    }

    fun inspectKey(privateKey: String, passphrase: String? = null): SshInspectedKey {
        val req = buildJsonObject {
            put("call", "ssh_inspect_key")
            put("private_key", privateKey)
            if (!passphrase.isNullOrEmpty()) put("passphrase", passphrase)
        }
        return decodeOk(invoke(req))
    }

    fun probeHostKey(host: String, port: Int = 22, timeoutMs: Long = 15_000L): SshHostKeyInfo {
        val req = buildJsonObject {
            put("call", "ssh_probe_host_key")
            put("host", host)
            put("port", port)
            put("timeout_ms", timeoutMs)
        }
        return decodeOk(invoke(req))
    }

    fun startInstall(request: SshInstallRequest): String {
        val req = buildJsonObject {
            put("call", "ssh_start_install")
            put("request", request.toJson())
        }
        val ok = invoke(req).jsonObject
        return ok["job_id"]?.jsonPrimitive?.contentOrNull
            ?: throw SshInstallerException("internal", "Missing job_id in SSH response.")
    }

    fun pollInstall(jobId: String): SshInstallSnapshot {
        val req = buildJsonObject {
            put("call", "ssh_poll_install")
            put("job_id", jobId)
        }
        return decodeOk(invoke(req))
    }

    fun submitRelayEnroll(jobId: String, signedRequestJson: String?) {
        val req = buildJsonObject {
            put("call", "ssh_submit_relay_enroll")
            put("job_id", jobId)
            if (signedRequestJson != null) put("signed_request", signedRequestJson)
        }
        invoke(req)
    }

    fun cancelInstall(jobId: String) {
        val req = buildJsonObject {
            put("call", "ssh_cancel_install")
            put("job_id", jobId)
        }
        invoke(req)
    }

    private fun invoke(request: JsonObject): JsonElement {
        val raw = nativeCall(SheprdJson.encodeToString(request))
        val root = try {
            SheprdJson.parseToJsonElement(raw).jsonObject
        } catch (e: Exception) {
            throw SshInstallerException("internal", "Invalid native SSH response: ${e.message}")
        }
        root["error"]?.jsonObject?.let { err ->
            val kind = err["kind"]?.jsonPrimitive?.contentOrNull ?: "ssh"
            val rule = err["rule"]?.jsonPrimitive?.contentOrNull
            val message = err["message"]?.jsonPrimitive?.contentOrNull ?: "SSH operation failed."
            throw SshInstallerException(rule ?: kind, message)
        }
        return root["ok"] ?: throw SshInstallerException("internal", "Empty SSH response.")
    }

    private inline fun <reified T> decodeOk(element: JsonElement): T =
        SheprdJson.decodeFromJsonElement(element)
}
