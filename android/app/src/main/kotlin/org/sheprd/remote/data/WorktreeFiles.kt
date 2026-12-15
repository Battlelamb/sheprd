package org.sheprd.remote.data

import android.content.Context
import android.security.keystore.KeyGenParameterSpec
import android.security.keystore.KeyProperties
import android.util.AtomicFile
import java.io.File
import java.io.IOException
import java.security.KeyStore
import java.security.MessageDigest
import javax.crypto.Cipher
import javax.crypto.KeyGenerator
import javax.crypto.SecretKey
import javax.crypto.spec.GCMParameterSpec
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import kotlinx.coroutines.withContext
import kotlinx.serialization.Serializable
import kotlinx.serialization.encodeToString
import kotlinx.serialization.json.Json
import org.sheprd.model.FileAnswer
import org.sheprd.model.FileQuery
import org.sheprd.model.WorkspaceKey
import org.sheprd.model.WorktreeDocument

internal class FileIssue(val code: String) : IOException(
    when (code) {
        "conflict" -> "The file changed on the computer. Compare before saving."
        "deleted" -> "File moved or deleted. You can save a draft as a copy."
        "moved" -> "Workspace changed. Reopen Files."
        "denied" -> "Protected file or unavailable path."
        "binary" -> "Binary or unsupported encoding."
        "large" -> "Preview is limited to 1 MiB."
        "readonly" -> "Cannot preserve this file’s format or permissions."
        "exists" -> "Choose a different name. That file already exists."
        "busy" -> "Computer busy. Try again."
        "upgrade" -> "Update Sheprd on this computer to open file links."
        else -> "Couldn’t complete the operation. Check the file before retrying."
    },
)

internal suspend fun FleetController.files(key: WorkspaceKey, request: FileQuery): FileAnswer {
    val (client, bearer) = sessionFor(key.device)
    val reply = client.files(key.workspace, request, bearer)
    reply.error?.let { throw FileIssue(it) }
    return reply
}

@Serializable
internal data class WorktreeDraft(val base: WorktreeDocument, val text: String, val previous: String? = null)

internal class FileDraftStore(context: Context, device: String) {
    private val alias = "worktree-" + hash(device)
    private val folder = File(context.noBackupFilesDir, alias)

    private fun key(): SecretKey {
        val keys = KeyStore.getInstance("AndroidKeyStore").apply { load(null) }
        (keys.getKey(alias, null) as? SecretKey)?.let { return it }
        val spec = KeyGenParameterSpec.Builder(alias, KeyProperties.PURPOSE_ENCRYPT or KeyProperties.PURPOSE_DECRYPT)
            .setBlockModes(KeyProperties.BLOCK_MODE_GCM)
            .setEncryptionPaddings(KeyProperties.ENCRYPTION_PADDING_NONE)
            .build()
        return KeyGenerator.getInstance("AES", "AndroidKeyStore").apply { init(spec) }.generateKey()
    }

    private fun read(id: String): Map<String, WorktreeDraft> {
        val file = AtomicFile(File(folder, id))
        if (!file.baseFile.exists()) return emptyMap()
        val bytes = file.readFully()
        val cipher = Cipher.getInstance("AES/GCM/NoPadding")
        cipher.init(Cipher.DECRYPT_MODE, key(), GCMParameterSpec(128, bytes, 0, 12))
        cipher.updateAAD(id.toByteArray())
        return Json.decodeFromString(cipher.doFinal(bytes, 12, bytes.size - 12).decodeToString())
    }

    suspend fun load(id: String) = withContext(Dispatchers.IO) { mutex.withLock { read(hash(id)) } }

    suspend fun update(id: String, path: String, draft: WorktreeDraft?) = withContext(Dispatchers.IO) {
        mutex.withLock {
            val name = hash(id)
            val all = read(name).toMutableMap()
            if (draft == null) all.remove(path) else all[path] = draft
            val file = AtomicFile(File(folder, name))
            if (all.isEmpty()) {
                file.delete()
                return@withLock
            }
            val bytes = Json.encodeToString(all).toByteArray()
            if (all.size > 12 || bytes.size > 8 * 1024 * 1024) throw IOException("Draft storage full")
            val cipher = Cipher.getInstance("AES/GCM/NoPadding")
            cipher.init(Cipher.ENCRYPT_MODE, key())
            cipher.updateAAD(name.toByteArray())
            val sealed = cipher.iv + cipher.doFinal(bytes)
            folder.mkdirs()
            val stream = file.startWrite()
            try {
                stream.write(sealed)
                file.finishWrite(stream)
            } catch (e: Exception) {
                file.failWrite(stream)
                throw e
            }
        }
    }

    suspend fun forget() = withContext(Dispatchers.IO) {
        mutex.withLock {
            KeyStore.getInstance("AndroidKeyStore").apply { load(null) }.deleteEntry(alias)
            folder.deleteRecursively()
        }
    }

    companion object {
        private val mutex = Mutex()
        private fun hash(s: String) = MessageDigest.getInstance("SHA-256").digest(s.toByteArray())
            .joinToString("") { "%02x".format(it) }
    }
}
