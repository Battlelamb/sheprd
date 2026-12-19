@file:OptIn(kotlinx.serialization.ExperimentalSerializationApi::class)

package org.sheprd.vault

import kotlinx.serialization.KSerializer
import kotlinx.serialization.SerialName
import kotlinx.serialization.Serializable
import kotlinx.serialization.encoding.Decoder
import kotlinx.serialization.encoding.Encoder
import kotlinx.serialization.json.JsonClassDiscriminator
import kotlinx.serialization.json.JsonDecoder
import kotlinx.serialization.json.JsonElement
import kotlinx.serialization.json.JsonEncoder
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.JsonPrimitive
import kotlinx.serialization.json.jsonObject
import kotlinx.serialization.json.jsonPrimitive

@Serializable
@JsonClassDiscriminator("kind")
sealed interface SyncMode {
    @Serializable @SerialName("replicate") data object Replicate : SyncMode
    @Serializable @SerialName("local_only") data object LocalOnly : SyncMode
    @Serializable @SerialName("brokered_lease")
    data class BrokeredLease(@SerialName("refresh_owner") val refreshOwner: String) : SyncMode
}

@Serializable
@JsonClassDiscriminator("kind")
sealed interface CredentialOrigin {
    @Serializable @SerialName("user") data object User : CredentialOrigin
    @Serializable @SerialName("sheprd") data class Sheprd(val feature: String, val account: String) : CredentialOrigin
}

@Serializable
data class VaultDelivery(
    @SerialName("entry_id") val entryId: String,
    val computer: String,
    val target: Target,
    val dest: String,
    val generation: Long,
    val state: State,
    val at: ULong,
    val receipt: String? = null,
    // Local metadata keeps the original remote key through a rename.
    val name: String? = null,
    val fingerprint: String? = null,
) {
    @Serializable
    enum class State {
        @SerialName("written") WRITTEN,
        @SerialName("removed") REMOVED,
    }

    @Serializable(with = TargetSerializer::class)
    data class Target(val workspace: String? = null)

    /** Rust's persisted DeliveryTarget differs from the API's VaultTarget. */
    object TargetSerializer : KSerializer<Target> {
        override val descriptor = JsonElement.serializer().descriptor

        override fun serialize(encoder: Encoder, value: Target) {
            val json = value.workspace?.let { JsonObject(mapOf("workspace" to JsonPrimitive(it))) } ?: JsonPrimitive("computer")
            (encoder as JsonEncoder).encodeJsonElement(json)
        }

        override fun deserialize(decoder: Decoder): Target {
            val json = (decoder as JsonDecoder).decodeJsonElement()
            if (json == JsonPrimitive("computer")) return Target()
            return Target(json.jsonObject.getValue("workspace").jsonPrimitive.also { require(it.isString) }.content)
        }
    }
}
