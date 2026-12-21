@file:OptIn(kotlinx.serialization.ExperimentalSerializationApi::class)

package org.sheprd.vault

import java.util.Base64
import kotlinx.serialization.EncodeDefault
import kotlinx.serialization.SerialName
import kotlinx.serialization.Serializable
import kotlinx.serialization.encodeToString
import kotlinx.serialization.json.Json

/** control/vault/{sync,lease}.rs. Count encoded bytes on the exact string sent. */
object VaultSyncWire {
    const val MAX_PUSH_BYTES = 16 * 1024 * 1024
    const val MAX_QUERY_BYTES = 64 * 1024
    const val MAX_LEASE_BYTES = 32 * 1024
    private val json = Json { ignoreUnknownKeys = true }

    fun encode(body: SyncPush) = bounded(json.encodeToString(body), MAX_PUSH_BYTES)
    fun encode(body: SyncPullQuery) = bounded(json.encodeToString(body), MAX_QUERY_BYTES)
    fun encode(body: SyncAck) = bounded(json.encodeToString(body), MAX_QUERY_BYTES)
    fun encode(body: LeaseRequest) = bounded(json.encodeToString(body), MAX_LEASE_BYTES)

    fun pushReply(text: String) = json.decodeFromString<SyncPushReply>(text)
    fun pullReply(text: String) = json.decodeFromString<SyncPullReply>(text)
    fun ackReply(text: String) = json.decodeFromString<SyncAckReply>(text)
    fun grant(text: String): LeaseGrant = try {
        json.decodeFromString<LeaseGrant>(bounded(text, MAX_LEASE_BYTES))
    } catch (_: IllegalArgumentException) {
        // Serialization exceptions can include a fragment of the original JSON.
        throw VaultFormatException("Invalid vault lease")
    }

    private fun bounded(text: String, max: Int): String {
        require(text.length <= max && text.encodeToByteArray().size <= max)
        return text
    }
}

private val idPattern = Regex("[a-zA-Z0-9_-]{1,64}")
private val hex = Regex("[a-fA-F0-9]{64}")

private fun checkSenders(recipient: String, seq: Map<String, ULong>) {
    require(hex.matches(recipient) && seq.size <= 48 && seq.keys.all(hex::matches))
}

@Serializable
enum class SyncKind {
    @SerialName("entry") ENTRY,
    @SerialName("delivery") DELIVERY,
    @SerialName("snapshot") SNAPSHOT,
    @SerialName("resync_request") RESYNC_REQUEST,
}

@Serializable
data class SyncEnvelope(
    val id: String,
    @SerialName("sender_member_id") val senderMemberId: String,
    @SerialName("recipient_member_id") val recipientMemberId: String,
    val seq: ULong,
    @SerialName("created_secs") val createdSecs: ULong,
    val kind: SyncKind,
    @SerialName("ciphertext_b64") val ciphertextB64: String,
) {
    init {
        require(idPattern.matches(id) && hex.matches(senderMemberId) && hex.matches(recipientMemberId))
        require(!senderMemberId.equals(recipientMemberId, ignoreCase = true) && seq > 0uL)
        val limit = 1024 * 1024
        require(ciphertextB64.length in 1..((limit + 2) / 3 * 4))
        val bytes = Base64.getDecoder().decode(ciphertextB64)
        require(bytes.size in 1..limit && Base64.getEncoder().encodeToString(bytes) == ciphertextB64)
    }

    internal val size: Int get() = ciphertextB64.length / 4 * 3 - ciphertextB64.takeLast(2).count { it == '=' }
    override fun toString() = "SyncEnvelope($kind, seq $seq)"
}

@Serializable
data class SyncPush(val envelopes: List<SyncEnvelope>) {
    init {
        require(envelopes.size in 1..64)
        require(envelopes.sumOf { it.ciphertextB64.length } <= VaultSyncWire.MAX_PUSH_BYTES)
    }
}

@Serializable
data class SyncPushReply(
    val accepted: ULong,
    val duplicate: ULong,
    @SerialName("dropped_unknown_recipient") val droppedUnknownRecipient: ULong,
)

@Serializable
data class SyncPullQuery(
    val recipient: String,
    @EncodeDefault @SerialName("after_seq") val afterSeq: Map<String, ULong> = emptyMap(),
) {
    init { checkSenders(recipient, afterSeq) }
}

@Serializable
data class SyncPullReply(
    val envelopes: List<SyncEnvelope>,
    @SerialName("resync_required") val resyncRequired: Boolean,
    @EncodeDefault val more: Boolean = false,
) {
    init { require(envelopes.size <= 64 && envelopes.sumOf { it.size } <= 8 * 1024 * 1024) }
}

@Serializable
data class SyncAck(val recipient: String, @SerialName("through_seq") val throughSeq: Map<String, ULong>) {
    init { checkSenders(recipient, throughSeq) }
}

@Serializable
data class SyncAckReply(val freed: ULong)

@Serializable
data class LeaseRequest(
    @SerialName("entry_id") val entryId: String,
    @EncodeDefault(EncodeDefault.Mode.NEVER) @SerialName("rejected_token_id") val rejectedTokenId: String? = null,
    // Optional fleet requester from the daemon's flattened LeaseQuery.
    @EncodeDefault(EncodeDefault.Mode.NEVER) val member: String? = null,
) {
    init {
        require(idPattern.matches(entryId) && (rejectedTokenId == null || hex.matches(rejectedTokenId)))
        require(member == null || hex.matches(member))
    }
}

@Serializable
data class LeaseGrant(
    @SerialName("access_token") val accessToken: String,
    @SerialName("expires_at_secs") val expiresAtSecs: ULong,
    @SerialName("token_id") val tokenId: String,
) {
    init { require(accessToken.encodeToByteArray().size in 1..16384 && hex.matches(tokenId)) }
    override fun toString() = "LeaseGrant(redacted)"
}
