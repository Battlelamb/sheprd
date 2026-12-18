package org.sheprd.remote.data

import java.io.File
import java.io.FileOutputStream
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
 * Every write updates the synced backup (`computers.json.bak`) before atomically replacing
 * `computers.json`, all serialized under one lock so concurrent updates cannot interleave,
 * overwrite the file with an empty list on a transient read error, or leave a stale backup
 * that could resurrect a forgotten pairing.
 */
internal class ComputersStore(
    private val file: File,
    private val logWarning: (String, Throwable?) -> Unit = { _, _ -> },
    private val writeFile: (File, ByteArray) -> Unit = ComputersStore::writeAtomicFile,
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
                    runCatching { writeFile(backupFile, encode(list)) }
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
                runCatching { writeFile(file, encode(recovered)) }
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

    /**
     * Updates the backup before replacing the primary file so a crash during normal writes
     * never leaves an older backup alongside a newer primary. If updating the backup fails,
     * the existing backup is preserved until the primary write succeeds, and only then deleted
     * so a failed write can neither destroy the last readable copy nor leave a stale backup.
     */
    private fun writeBoth(list: List<Computer>) {
        val bytes = encode(list)
        val backupError = try {
            writeFile(backupFile, bytes)
            null
        } catch (e: Exception) {
            logWarning("Could not update ${backupFile.name}; writing ${file.name} before removing stale backup", e)
            e
        }
        writeFile(file, bytes)
        if (backupError != null) {
            deleteStaleBackupOrThrow(backupError)
        }
    }

    private fun deleteStaleBackupOrThrow(cause: Exception) {
        try {
            if (Files.deleteIfExists(backupFile.toPath())) {
                backupFile.parentFile?.let(::syncDirectory)
            }
        } catch (deleteError: Exception) {
            cause.addSuppressed(deleteError)
            throw cause
        }
    }

    companion object {
        internal fun writeAtomicFile(target: File, bytes: ByteArray) {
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
            } catch (e: Exception) {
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
}
