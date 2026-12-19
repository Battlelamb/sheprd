package org.sheprd.vault

import kotlinx.serialization.KSerializer
import kotlinx.serialization.SerialName
import kotlinx.serialization.Serializable
import kotlinx.serialization.SerializationException
import kotlinx.serialization.json.Json

// The vault phone API, version 1 (docs/mobile-secret-vault-plan.md, Delivery > Wire).
// Enums a newer daemon may extend decode an unknown word as UNKNOWN instead of failing.

/** Where a secret was asked for. */
@Serializable
enum class VaultRequestSource {
    @SerialName("chat") CHAT,
    @SerialName("command") COMMAND,
    UNKNOWN,
}

/** One pending secret request, as the daemon parsed it: these fields, not the agent's text, are what the card shows. */
@Serializable
data class VaultRequest(
    val id: String,
    val pane: String,
    val workspace: String? = null,
    val computer: String = "",
    val worktree: String? = null,
    val repository: String? = null,
    val key: String,
    val dest: String,
    val title: String = "",
    val reason: String = "",
    val source: VaultRequestSource = VaultRequestSource.UNKNOWN,
    val created: Long = 0,
) {
    /** Where a delivery answering this request goes: the asking workspace, or the computer when there is none. */
    val target: VaultTarget
        get() = workspace?.let(VaultTarget::workspace) ?: VaultTarget.computer()
}

@Serializable
data class VaultRequestsResponse(val requests: List<VaultRequest> = emptyList())

/** A delivery's target: the whole computer, or one workspace on it. */
@Serializable
data class VaultTarget(val kind: Kind, val workspace: String? = null) {
    @Serializable
    enum class Kind {
        @SerialName("computer") COMPUTER,
        @SerialName("workspace") WORKSPACE,
        UNKNOWN,
    }

    companion object {
        fun computer() = VaultTarget(Kind.COMPUTER)

        fun workspace(id: String) = VaultTarget(Kind.WORKSPACE, id)
    }
}

/** One value to write. [value] is the secret: it is never logged, and [toString] leaves it out. */
@Serializable
data class VaultDeliverItem(
    val name: String,
    val value: String,
    val target: VaultTarget,
    val dest: String,
    val request: String? = null,
    @SerialName("allow_tracked") val allowTracked: Boolean = false,
    @SerialName("expected_generation") val expectedGeneration: Long? = null,
) {
    override fun toString(): String =
        "VaultDeliverItem(name=$name, value=redacted, target=$target, dest=$dest, request=$request, allowTracked=$allowTracked)"
}

@Serializable
data class VaultDeliverRequest(val items: List<VaultDeliverItem>) {
    override fun toString(): String = "VaultDeliverRequest(items=$items)"
}

@Serializable
enum class VaultDeliverStatus {
    @SerialName("written") WRITTEN,
    @SerialName("refused") REFUSED,
    UNKNOWN,
}

/** Why a daemon refused one item. */
@Serializable
enum class VaultRefusal {
    @SerialName("unknown_request") UNKNOWN_REQUEST,
    @SerialName("request_mismatch") REQUEST_MISMATCH,
    @SerialName("invalid_name") INVALID_NAME,
    @SerialName("invalid_destination") INVALID_DESTINATION,
    @SerialName("too_large") TOO_LARGE,
    @SerialName("no_workspace") NO_WORKSPACE,
    @SerialName("outside_root") OUTSIDE_ROOT,
    @SerialName("not_ignored") NOT_IGNORED,
    @SerialName("superseded") SUPERSEDED,
    @SerialName("write_failed") WRITE_FAILED,
    UNKNOWN,
}

/** The answer for one delivered item; never holds a value. */
@Serializable
data class VaultDeliverReceipt(
    val name: String,
    val status: VaultDeliverStatus = VaultDeliverStatus.UNKNOWN,
    val generation: Long? = null,
    val summary: String? = null,
    val reason: VaultRefusal? = null,
)

@Serializable
data class VaultDeliverResponse(val receipts: List<VaultDeliverReceipt> = emptyList())

@Serializable
data class VaultRemoveItem(
    val name: String,
    val target: VaultTarget,
    val dest: String,
    val generation: Long,
)

@Serializable
data class VaultRemoveRequest(val items: List<VaultRemoveItem>)

@Serializable
enum class VaultRemoveStatus {
    @SerialName("removed") REMOVED,
    @SerialName("superseded") SUPERSEDED,
    @SerialName("absent") ABSENT,
    UNKNOWN,
}

@Serializable
data class VaultRemoveReceipt(val name: String, val status: VaultRemoveStatus = VaultRemoveStatus.UNKNOWN)

@Serializable
data class VaultRemoveResponse(val receipts: List<VaultRemoveReceipt> = emptyList())

/** What a computer holds from this phone. */
@Serializable
data class VaultHeld(
    val name: String,
    val target: VaultTarget,
    val worktree: String? = null,
    val dest: String,
    val generation: Long,
    val written: Long,
)

@Serializable
data class VaultHeldResponse(val held: List<VaultHeld> = emptyList())

/** Encodes and decodes the vault phone API's bodies. */
object VaultWire {
    /** The most items one deliver or remove call takes. */
    const val MAX_ITEMS = 16

    internal val json = Json {
        ignoreUnknownKeys = true
        coerceInputValues = true
        explicitNulls = false
        encodeDefaults = false
    }

    fun encodeDeliver(body: VaultDeliverRequest): String {
        require(body.items.size <= MAX_ITEMS) { "At most $MAX_ITEMS items per delivery" }
        return json.encodeToString(VaultDeliverRequest.serializer(), body)
    }

    fun encodeRemove(body: VaultRemoveRequest): String {
        require(body.items.size <= MAX_ITEMS) { "At most $MAX_ITEMS items per removal" }
        return json.encodeToString(VaultRemoveRequest.serializer(), body)
    }

    fun decodeRequests(text: String): VaultRequestsResponse = decode(VaultRequestsResponse.serializer(), text)

    fun decodeDeliver(text: String): VaultDeliverResponse = decode(VaultDeliverResponse.serializer(), text)

    fun decodeRemove(text: String): VaultRemoveResponse = decode(VaultRemoveResponse.serializer(), text)

    fun decodeHeld(text: String): VaultHeldResponse = decode(VaultHeldResponse.serializer(), text)

    private fun <T> decode(serializer: KSerializer<T>, text: String): T = try {
        json.decodeFromString(serializer, text)
    } catch (e: SerializationException) {
        throw VaultFormatException("The computer's vault answer is not valid", e)
    } catch (e: IllegalArgumentException) {
        throw VaultFormatException("The computer's vault answer is not valid", e)
    }
}
