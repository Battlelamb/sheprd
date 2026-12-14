package org.sheprd.remote.data

import android.content.Context
import android.net.Uri
import android.security.keystore.KeyGenParameterSpec
import android.security.keystore.KeyProperties
import android.util.AtomicFile
import java.io.DataInputStream
import java.io.DataOutputStream
import java.io.File
import java.security.KeyStore
import java.util.UUID
import javax.crypto.Cipher
import javax.crypto.KeyGenerator
import javax.crypto.SecretKey
import javax.crypto.spec.GCMParameterSpec
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import kotlinx.coroutines.withContext
import kotlinx.serialization.EncodeDefault
import kotlinx.serialization.ExperimentalSerializationApi
import kotlinx.serialization.SerialName
import kotlinx.serialization.Serializable
import kotlinx.serialization.encodeToString
import kotlinx.serialization.json.encodeToJsonElement
import org.sheprd.model.ChatCommand
import org.sheprd.model.Cursor
import org.sheprd.model.OptionCategory
import org.sheprd.model.OptionKind
import org.sheprd.model.PaneKey
import org.sheprd.model.SheprdJson
import org.sheprd.model.Transcript
import org.sheprd.model.TranscriptStatus
import org.sheprd.model.hints

@Serializable
internal data class DeliveryTarget(
    val epoch: String,
    val agent: String,
    val model: String?,
    @SerialName("auto_accept") val autoAccept: Boolean,
    val seq: Long? = null,
) {
    val label get() = listOfNotNull(agent, model, if (autoAccept) "Auto-accept on" else "Auto-accept off").joinToString(" · ")

    companion object {
        fun of(chat: Transcript, cursor: Cursor) = DeliveryTarget(
            cursor.epoch,
            chat.agent,
            chat.options.firstNotNullOfOrNull {
                if (it.category == OptionCategory.MODEL) (it.kind as? OptionKind.Select)?.current else null
            },
            chat.autoAccept,
        )
    }
}

@OptIn(ExperimentalSerializationApi::class)
@Serializable
internal data class PhonePrompt(
    val key: PaneKey,
    val pin: String,
    val cursor: Cursor,
    val target: DeliveryTarget,
    val text: String,
    // Encoding may happen in the same millisecond as construction. Omitting
    // a dynamic default would reset message age or identity on recovery.
    @EncodeDefault val created: Long = System.currentTimeMillis(),
    @EncodeDefault val id: String = UUID.randomUUID().toString(),
    val slot: String = "",
    val uncertain: Boolean = false,
    val refusal: String? = null,
) {
    val age get() = System.currentTimeMillis() - created
}

internal data class SavedPrompt(val message: PhonePrompt, val pictures: List<ByteArray>) {
    val size get() = message.text.toByteArray().size + pictures.sumOf { it.size }
    val expired get() = message.age >= 7 * 86_400_000L
    val id get() = message.id

    fun revised(text: String, photos: List<ByteArray>, duplicate: Boolean = false): SavedPrompt {
        if (message.uncertain && !duplicate) return this
        return SavedPrompt(message.copy(text = text, id = UUID.randomUUID().toString(), uncertain = false, refusal = null), photos)
    }

    fun mayResume(chat: Transcript, live: Cursor, offlineMillis: Long): Boolean =
        offlineMillis in 0L..30_000L && message.age in 0L..30_000L &&
            !message.uncertain && message.refusal == null && pictures.isEmpty() &&
            message.cursor == live && message.target == DeliveryTarget.of(chat, live) && !chat.autoAccept &&
            chat.promptDelivery && !chat.readOnly && chat.auth == null && chat.permissions.isEmpty() &&
            chat.status == TranscriptStatus.Idle && chat.queued.isEmpty() && !message.text.trimStart().startsWith("/")
}

internal fun List<SavedPrompt>.withinLimits(): Boolean =
    size <= 50 && sumOf { it.size } <= 32 * 1024 * 1024 &&
        groupingBy { it.message.key }.eachCount().all { it.value <= 10 } &&
        all { it.message.text.toByteArray().size <= 262144 && it.pictures.size <= 4 &&
            it.pictures.all { image -> image.size in 1..3_500_000 } }

/** The picker grant may disappear on restart. Copy every picture or refuse the entire send. */
internal suspend fun readPictures(context: Context, uris: List<Uri>): List<ByteArray> = withContext(Dispatchers.IO) {
    require(uris.size <= 4)
    uris.map { uri ->
        requireNotNull(context.contentResolver.openInputStream(uri)).use { input ->
            val buffer = ByteArray(3_500_001)
            var count = 0
            while (count < buffer.size) {
                val n = input.read(buffer, count, buffer.size - count)
                if (n <= 0) break
                count += n
            }
            require(count in 1..3_500_000)
            buffer.copyOf(count)
        }
    }
}

private fun deviceOutbox(context: Context): OutboxDisk {
    val dir = File(context.noBackupFilesDir, "phone-outbox")
    val alias = "sheprd-private-outbox-v1"
    val keys by lazy { KeyStore.getInstance("AndroidKeyStore").apply { load(null) } }

    fun secret(create: Boolean): SecretKey? {
        (keys.getKey(alias, null) as? SecretKey)?.let { return it }
        if (!create) return null
        check(!keys.containsAlias(alias))
        return KeyGenerator
            .getInstance(KeyProperties.KEY_ALGORITHM_AES, "AndroidKeyStore").run {
                init(KeyGenParameterSpec.Builder(alias, KeyProperties.PURPOSE_ENCRYPT or KeyProperties.PURPOSE_DECRYPT)
                    .setBlockModes(KeyProperties.BLOCK_MODE_GCM)
                    .setEncryptionPaddings(KeyProperties.ENCRYPTION_PADDING_NONE).setKeySize(256).build())
                generateKey()
            }
    }
    return OutboxDisk(dir, ::secret) { keys.deleteEntry(alias) }
}

/** One encrypted record per message. No picker URIs, auth tokens or upload handles on disk. */
internal class OutboxDisk(
    private val dir: File,
    private val secret: (create: Boolean) -> SecretKey?,
    private val deleteKey: () -> Unit,
) {
    private fun cipher() = Cipher.getInstance("AES/GCM/NoPadding")

    private fun readRecord(file: File, key: SecretKey): SavedPrompt =
        DataInputStream(AtomicFile(file).openRead()).use { input ->
            // Bound even a damaged length before allocating the encrypted payload.
            require(file.length() in 28L..16_000_028L)
            val cipher = cipher()
            val iv = ByteArray(12).also { input.readFully(it) }
            cipher.init(Cipher.DECRYPT_MODE, key, GCMParameterSpec(128, iv))
            DataInputStream(cipher.doFinal(input.readBytes()).inputStream()).use { data ->
                fun block(max: Int): ByteArray {
                    val size = data.readInt()
                    require(size in 1..max)
                    return ByteArray(size).also { data.readFully(it) }
                }
                val message = SheprdJson.decodeFromString<PhonePrompt>(block(2_000_000).decodeToString())
                val count = data.readInt()
                require(count in 0..4)
                require(message.slot == file.nameWithoutExtension)
                val row = SavedPrompt(message, List(count) { block(3_500_000) })
                require(data.read() == -1 && listOf(row).withinLimits())
                row
            }
        }

    // Only a confirmed discard may remove a damaged record. Retry it first
    // in case the key or the file has become available since the warning.
    fun read(discard: Set<File> = emptySet()): Pair<List<SavedPrompt>, Set<File>> {
        if (!dir.exists()) return emptyList<SavedPrompt>() to emptySet()
        val files = checkNotNull(dir.listFiles()).filter { it.extension == "msg" }.sortedBy { it.name }
        if (files.isEmpty()) return emptyList<SavedPrompt>() to emptySet()
        val key = secret(false)
        val failed = mutableSetOf<File>()
        val restored = files.mapNotNull { file ->
            try {
                readRecord(file, requireNotNull(key))
            } catch (e: CancellationException) {
                throw e
            } catch (_: Exception) {
                if (file in discard) {
                    AtomicFile(file).delete()
                    check(!file.exists())
                } else failed.add(file)
                null
            }
        }
        if (restored.isEmpty() && failed.isEmpty()) deleteKey()
        return restored to failed
    }

    fun save(old: List<SavedPrompt>, rows: List<SavedPrompt>) {
        // Slot is stable through edits and retries, unlike the attempt UUID.
        dir.mkdirs()
        for (row in rows) {
            if (old.any { it === row }) continue
            val file = AtomicFile(File(dir, row.message.slot + ".msg"))
            val cipher = cipher().apply { init(Cipher.ENCRYPT_MODE, checkNotNull(secret(true))) }
            val bytes = java.io.ByteArrayOutputStream()
            DataOutputStream(bytes).use { data ->
                fun block(value: ByteArray) { data.writeInt(value.size); data.write(value) }
                block(SheprdJson.encodeToString(row.message).encodeToByteArray())
                data.writeInt(row.pictures.size)
                row.pictures.forEach { block(it) }
            }
            val stream = file.startWrite()
            try {
                stream.write(cipher.iv)
                stream.write(cipher.doFinal(bytes.toByteArray()))
                file.finishWrite(stream)
            } catch (failure: Exception) {
                file.failWrite(stream)
                throw failure
            }
        }
        for (row in old) if (rows.none { it.message.slot == row.message.slot }) {
            val file = File(dir, row.message.slot + ".msg")
            AtomicFile(file).delete()
            check(!file.exists())
        }
        // A failed record can become readable again. Never retire its key early.
        if (rows.isEmpty() && old.isNotEmpty() && dir.listFiles()?.none { it.extension == "msg" } == true) deleteKey()
    }
}

internal class PhoneOutbox(private val disk: OutboxDisk, private val scope: CoroutineScope) {
    constructor(context: Context, scope: CoroutineScope) : this(deviceOutbox(context), scope)

    private val damaged = MutableStateFlow<Set<File>>(emptySet())
    val unreadable = damaged.asStateFlow()
    private val lock = Mutex()
    private var loaded = false
    private val forgotten = java.util.concurrent.ConcurrentHashMap.newKeySet<String>()
    val rows = MutableStateFlow<List<SavedPrompt>>(emptyList())
    val progress = MutableStateFlow<Map<PaneKey, String>>(emptyMap())
    val error = MutableStateFlow<String?>(null)
    val uploading = MutableStateFlow<Set<PaneKey>>(emptySet())

    fun stopUpload(key: PaneKey) {
        if (key !in uploading.value) return
        uploading.update { it - key }
        progress.update { if (key in it) it + (key to "Stopping send…") else it }
    }

    fun forget(device: String) {
        forgotten.add(device)
        scope.launch { load() }
    }

    suspend fun load() = change { it }

    suspend fun canSendContext(key: PaneKey, pin: String): Boolean = lock.withLock {
        loaded && damaged.value.isEmpty() && key.device !in forgotten &&
            rows.value.none { it.message.key == key && it.message.pin == pin && !it.expired }
    }

    suspend fun recover(discard: Set<File> = emptySet()) = change(reload = true, discard = discard) { it }

    private suspend fun change(
        reload: Boolean = false,
        discard: Set<File> = emptySet(),
        transform: (List<SavedPrompt>) -> List<SavedPrompt>,
    ): Boolean =
        withContext(Dispatchers.IO) {
            lock.withLock {
                try {
                    if (!loaded || reload) {
                        val (restored, failed) = disk.read(discard.intersect(damaged.value))
                        damaged.value = failed
                        rows.value = restored
                        loaded = true
                    }
                    val next = transform(rows.value).filterNot { it.expired || it.message.key.device in forgotten }
                    if (!next.withinLimits() || next.size + damaged.value.size > 50) {
                        error.value = "Outbox full or message too large. Your draft was kept."
                        return@withLock false
                    }
                    disk.save(rows.value, next)
                    rows.value = next
                    error.value = null
                    true
                } catch (e: CancellationException) {
                    throw e
                } catch (_: Exception) {
                    error.value = "Couldn’t access the private outbox. Unlock the phone or check free space."
                    false
                }
            }
        }

    suspend fun enqueue(row: SavedPrompt) = row.message.key.device !in forgotten && change { old ->
        val last = old.lastOrNull()?.message?.slot?.substringBefore('-')?.toLongOrNull() ?: 0L
        old + row.copy(message = row.message.copy(slot = maxOf(last + 1, row.message.created).toString() + "-" + row.id))
    } && row.message.key.device !in forgotten

    suspend fun edit(row: SavedPrompt, remove: Boolean = false, duplicate: Boolean = false): Boolean {
        if (progress.value.containsKey(row.message.key) || row.expired) return false
        var applied = false
        return change { list ->
            list.mapNotNull { old ->
                when {
                    old.id != row.id -> old
                    remove -> { applied = true; null }
                    old.message.uncertain && !duplicate -> old
                    else -> old.revised(row.message.text, row.pictures, duplicate).also { applied = it !== old }
                }
            }
        } && applied && row.message.key.device !in forgotten
    }

    suspend fun deliver(
        fleet: FleetController,
        batch: List<SavedPrompt>,
        target: DeliveryTarget,
        checkOnly: Boolean = false,
        automatic: Boolean = false,
        active: () -> Boolean = { true },
    ) {
        val key = batch.first().message.key
        if (automatic && damaged.value.isNotEmpty()) return
        val before = progress.value
        if (key in before || !progress.compareAndSet(before, before + (key to "Checking delivery…"))) return
        try {
            for (row in batch) {
                val msg = row.message
                fun first() = rows.value.firstOrNull { it.message.key == key && it.message.pin == msg.pin }?.id == row.id
                if (!active() || !first() || row.expired || msg.uncertain != checkOnly || key.device in forgotten) return
                val (client, bearer) = fleet.sessionFor(key.device)
                if (client.fingerprint.hex != msg.pin) return
                val command = if (checkOnly) null else {
                    if (target.epoch != msg.target.epoch) return
                    val ids = row.pictures.mapIndexed { index, bytes ->
                        uploading.update { it + key }
                        progress.update { it + (key to "Uploading picture ${index + 1} of ${row.pictures.size}…") }
                        val upload = client.uploadChatImage(bytes, key.pane, bearer)
                        if (key !in uploading.value || !active()) return
                        uploading.update { it - key }
                        upload
                    }
                    progress.update { it + (key to "Sending to ${target.agent}…") }
                    if (!change { list -> list.map {
                        if (it.id == msg.id) it.copy(message = it.message.copy(uncertain = true, target = target)) else it
                    } } || !first() || key.device in forgotten) return
                    ChatCommand.Prompt(msg.text, ids, fleet.settings.value.shortcuts.hints())
                }
                if (!active()) return
                val guarded = if (automatic) target.copy(seq = msg.cursor.seq) else target
                val reply = client.delivery(key.pane, msg.id, bearer, SheprdJson.encodeToJsonElement(guarded), command)
                when (reply.status) {
                    "accepted" -> if (!change { rows -> rows.filterNot { it.id == msg.id } }) return
                    "rejected", "full", "unsupported", "gone" -> {
                        change { rows -> rows.map {
                            if (it.id != msg.id) it else it.copy(message = it.message.copy(
                                id = UUID.randomUUID().toString(), uncertain = false, refusal = reply.reason ?: reply.status,
                            ))
                        } }
                        return
                    }
                    else -> {
                        error.value = "No confirmed receipt. Check the chat before sending another copy."
                        return
                    }
                }
                if (checkOnly) return
            }
        } catch (e: CancellationException) {
            throw e
        } catch (_: Exception) {
            error.value = if (rows.value.firstOrNull { it.message.key == key }?.message?.uncertain == true)
                "Connection interrupted. Check delivery before retrying."
            else "Upload interrupted. Review the saved message and try again."
        } finally {
            uploading.update { it - key }
            progress.update { it - key }
        }
    }
}
