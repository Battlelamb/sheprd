package org.sheprd.remote.data

import java.io.File
import java.io.FileOutputStream
import java.io.IOException
import java.nio.channels.FileChannel
import java.nio.file.AtomicMoveNotSupportedException
import java.nio.file.Files
import java.nio.file.StandardCopyOption
import java.nio.file.StandardOpenOption
import kotlinx.serialization.builtins.ListSerializer
import org.sheprd.model.Computer
import org.sheprd.model.SheprdJson

/**
 * Crash-safe, thread-safe persistence for paired computers (`computers.json`).
 *
 * Every write goes through a synced temporary file and atomic rename, followed by a matching
 * backup (`computers.json.bak`), all serialized under one lock so concurrent updates cannot
 * interleave or overwrite the file with an empty list on a transient read error.
 */
internal class ComputersStore(
    private val file: File,
    private val logWarning: (String, Throwable?) -> Unit = { _, _ -> },
) {
    private val backupFile = File(file.parentFile, "${file.name}.bak")
    private val lock = Any()

    private sealed interface ReadOutcome {
        data object Missing : ReadOutcome
        data class Loaded(val computers: List<Computer>) : ReadOutcome
        data class Unreadable(val cause: Throwable) : ReadOutcome
    }

    fun load(): List<Computer> = synchronized(lock) {
        when (val outcome = readStrict()) {
            is ReadOutcome.Loaded -> outcome.computers
            ReadOutcome.Missing -> emptyList()
            is ReadOutcome.Unreadable -> {
                logWarning("Could not read ${file.name}; returning empty list", outcome.cause)
                emptyList()
            }
        }
    }

    fun save(list: List<Computer>): Boolean = synchronized(lock) {
        try {
            writeBoth(list)
            true
        } catch (e: Exception) {
            logWarning("Could not save ${file.name}", e)
            false
        }
    }

    /**
     * Atomically reads, transforms, and persists the computer list under [lock].
     *
     * When the on-disk file and its backup are both unreadable, [fallback] controls whether
     * recovery is allowed: `null` preserves the unreadable file instead of clobbering it with
     * `[]`, while a non-null fallback seeds the mutation (e.g. when explicitly pairing a new
     * computer).
     */
    fun <R> mutate(
        fallback: List<Computer>? = null,
        transform: (List<Computer>) -> Pair<List<Computer>, R>,
    ): R? = synchronized(lock) {
        val outcome = readStrict()
        val current = when (outcome) {
            is ReadOutcome.Loaded -> outcome.computers
            ReadOutcome.Missing -> emptyList()
            is ReadOutcome.Unreadable -> {
                if (fallback == null) {
                    logWarning("Refusing to overwrite unreadable ${file.name}", outcome.cause)
                    return null
                }
                logWarning("Replacing unreadable ${file.name} during explicit mutation", outcome.cause)
                fallback
            }
        }
        val (next, result) = transform(current)
        if (next != current || outcome is ReadOutcome.Unreadable) {
            try {
                writeBoth(next)
            } catch (e: Exception) {
                logWarning("Could not persist ${file.name}", e)
            }
        }
        result
    }

    private fun readStrict(): ReadOutcome {
        var primaryError: Throwable? = null
        if (file.exists()) {
            try {
                val list = decode(file.readText())
                if (!backupFile.exists()) {
                    runCatching { writeAtomic(backupFile, encode(list)) }
                        .onFailure { logWarning("Could not seed ${backupFile.name}", it) }
                }
                return ReadOutcome.Loaded(list)
            } catch (e: Exception) {
                primaryError = e
                logWarning("Primary ${file.name} unreadable; checking ${backupFile.name}", e)
            }
        }
        if (backupFile.exists()) {
            try {
                val recovered = decode(backupFile.readText())
                logWarning("Recovered ${file.name} from ${backupFile.name}", primaryError)
                runCatching { writeAtomic(file, encode(recovered)) }
                    .onFailure { logWarning("Could not repair ${file.name} from backup", it) }
                return ReadOutcome.Loaded(recovered)
            } catch (e: Exception) {
                logWarning("Backup ${backupFile.name} is also unreadable", e)
                return ReadOutcome.Unreadable(primaryError ?: e)
            }
        }
        return if (primaryError != null) ReadOutcome.Unreadable(primaryError) else ReadOutcome.Missing
    }

    private fun encode(list: List<Computer>): ByteArray =
        SheprdJson.encodeToString(ListSerializer(Computer.serializer()), list).encodeToByteArray()

    private fun decode(text: String): List<Computer> =
        SheprdJson.decodeFromString(ListSerializer(Computer.serializer()), text)

    private fun writeBoth(list: List<Computer>) {
        val bytes = encode(list)
        writeAtomic(file, bytes)
        runCatching { writeAtomic(backupFile, bytes) }
            .onFailure { logWarning("Could not update ${backupFile.name}", it) }
    }

    private fun writeAtomic(target: File, bytes: ByteArray) {
        val parent = target.parentFile
        if (parent != null && !parent.exists()) parent.mkdirs()
        val tmp = File(parent, "${target.name}.tmp")
        try {
            FileOutputStream(tmp).use { out ->
                out.write(bytes)
                out.flush()
                out.fd.sync()
            }
            try {
                Files.move(
                    tmp.toPath(),
                    target.toPath(),
                    StandardCopyOption.ATOMIC_MOVE,
                    StandardCopyOption.REPLACE_EXISTING,
                )
            } catch (_: AtomicMoveNotSupportedException) {
                Files.move(
                    tmp.toPath(),
                    target.toPath(),
                    StandardCopyOption.REPLACE_EXISTING,
                )
            }
            if (parent != null) syncDirectory(parent)
        } catch (e: IOException) {
            tmp.delete()
            throw e
        }
    }

    private fun syncDirectory(dir: File) {
        runCatching {
            FileChannel.open(dir.toPath(), StandardOpenOption.READ).use { it.force(true) }
        }
    }
}
