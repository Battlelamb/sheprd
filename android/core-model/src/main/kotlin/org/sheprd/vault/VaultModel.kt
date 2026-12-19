package org.sheprd.vault

import kotlinx.serialization.EncodeDefault
import kotlinx.serialization.ExperimentalSerializationApi
import kotlinx.serialization.SerialName
import kotlinx.serialization.Serializable
import kotlinx.serialization.SerializationException
import kotlinx.serialization.json.Json

/**
 * Who a secret may be offered to. Empty means "ask me every time, anywhere".
 * Computers are kept by device id so a renamed computer keeps its secrets.
 */
@Serializable
data class VaultScope(
    @SerialName("any_computer") val anyComputer: Boolean = false,
    val computers: List<String> = emptyList(),
    val repositories: List<String> = emptyList(),
) {
    /** The destination a deploy or send uses when it names none. */
    val defaultDestination: String
        get() = if (anyComputer) DESTINATION_ENV else DESTINATION_ENV_FILE

    companion object {
        const val DESTINATION_ENV = "env"
        const val DESTINATION_ENV_FILE = "env-file:.env.local"
    }
}

/** One vault record. Its value is only ever present as [sealed]. */
@OptIn(ExperimentalSerializationApi::class)
@Serializable
data class VaultEntry(
    val id: String,
    val name: String,
    val label: String = "",
    val note: String = "",
    val scope: VaultScope = VaultScope(),
    @SerialName("default_destination") val defaultDestination: String = scope.defaultDestination,
    val created: Long,
    val updated: Long,
    val sealed: String,
    @EncodeDefault(EncodeDefault.Mode.NEVER) val sync: SyncMode = SyncMode.Replicate,
    @EncodeDefault(EncodeDefault.Mode.NEVER) val origin: CredentialOrigin = CredentialOrigin.User,
    @EncodeDefault(EncodeDefault.Mode.NEVER) val deliveries: List<VaultDelivery> = emptyList(),
) {
    /** A delayed receipt cannot replace a newer write or resurrect a removed copy. */
    fun record(delivery: VaultDelivery): VaultEntry {
        require(delivery.entryId == id && delivery.generation > 0)
        val index = deliveries.indexOfFirst {
            it.computer == delivery.computer && it.target == delivery.target && it.dest == delivery.dest
        }
        if (index < 0) return copy(deliveries = deliveries + delivery)
        val old = deliveries[index]
        require(delivery.generation > old.generation ||
            (delivery.generation == old.generation && delivery.state == VaultDelivery.State.REMOVED))
        return copy(deliveries = deliveries.toMutableList().apply { set(index, delivery) })
    }

    val canSend: Boolean get() = sync == SyncMode.Replicate && origin == CredentialOrigin.User
    val deployable: Boolean get() = canSend && scope.anyComputer && scope.repositories.isEmpty()
    fun allowsComputer(device: String) = canSend && scope.repositories.isEmpty() &&
        (scope.anyComputer || device in scope.computers)
}

/** The vault file: metadata and sealed values, encrypted at rest by the platform. */
@Serializable
data class VaultFile(
    val version: Int = VERSION,
    val entries: List<VaultEntry> = emptyList(),
) {
    fun entry(id: String): VaultEntry? = entries.firstOrNull { it.id == id }

    companion object {
        const val VERSION = 1
    }
}

/** Encodes the vault file JSON shared by iOS and Android. */
object VaultCodec {
    private val json = Json {
        encodeDefaults = true
        ignoreUnknownKeys = true
        explicitNulls = false
    }

    fun encode(file: VaultFile): String = json.encodeToString(VaultFile.serializer(), file)

    fun decode(text: String): VaultFile {
        val file = try {
            json.decodeFromString(VaultFile.serializer(), text)
        } catch (e: SerializationException) {
            throw VaultFormatException("The vault file is not valid JSON", e)
        } catch (e: IllegalArgumentException) {
            throw VaultFormatException("The vault file is not valid JSON", e)
        }
        if (file.version != VaultFile.VERSION) {
            throw VaultFormatException("Unsupported vault version ${file.version}")
        }
        return file
    }
}

class VaultFormatException(message: String, cause: Throwable? = null) : Exception(message, cause)
