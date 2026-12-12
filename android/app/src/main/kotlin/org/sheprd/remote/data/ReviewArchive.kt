package org.sheprd.remote.data

import android.content.Context
import android.security.keystore.KeyGenParameterSpec
import android.security.keystore.KeyProperties
import android.util.AtomicFile
import java.io.File
import java.security.KeyStore
import java.security.MessageDigest
import javax.crypto.Cipher
import javax.crypto.KeyGenerator
import javax.crypto.SecretKey
import javax.crypto.spec.GCMParameterSpec
import kotlinx.coroutines.*
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import kotlinx.serialization.encodeToString
import org.sheprd.github.*
import org.sheprd.model.SheprdJson

/** Device-only encrypted files. Serial access fences late saves against sign-out. */
internal class ReviewArchive(context: Context) {
    private val directory = File(context.noBackupFilesDir, "review-v1")
    private val lock = Mutex()
    private val alias = "sheprd_review_v1"
    private var epoch = 0L

    private fun store() = KeyStore.getInstance("AndroidKeyStore").apply { load(null) }

    private fun key(): SecretKey {
        (store().getKey(alias, null) as? SecretKey)?.let { return it }
        return KeyGenerator.getInstance("AES", "AndroidKeyStore").apply {
            init(KeyGenParameterSpec.Builder(alias, KeyProperties.PURPOSE_ENCRYPT or KeyProperties.PURPOSE_DECRYPT)
                .setBlockModes(KeyProperties.BLOCK_MODE_GCM)
                .setEncryptionPaddings(KeyProperties.ENCRYPTION_PADDING_NONE).setKeySize(256).build())
        }.generateKey()
    }

    private fun file(pr: GitHubPullSummary, login: String, kind: String): File {
        val bytes = MessageDigest.getInstance("SHA-256").digest((pr.id + "/" + login).lowercase().toByteArray())
        return File(directory, bytes.joinToString("") { "%02x".format(it) } + "." + kind)
    }

    private fun read(file: File, limit: Int): String? {
        if (!file.exists()) return null
        require(file.length() in 28L..(limit + 28L))
        val data = AtomicFile(file).readFully()
        val cipher = Cipher.getInstance("AES/GCM/NoPadding")
        cipher.init(Cipher.DECRYPT_MODE, key(), GCMParameterSpec(128, data, 0, 12))
        cipher.updateAAD(file.name.toByteArray())
        return cipher.doFinal(data, 12, data.size - 12).decodeToString()
    }

    private fun write(file: File, value: String, limit: Int) {
        val plain = value.encodeToByteArray()
        require(plain.size <= limit)
        check(directory.isDirectory || directory.mkdirs())
        val other = directory.listFiles().orEmpty().filter { it != file && it.extension == file.extension }
        if (file.extension == "patch") {
            other.sortedByDescending { it.lastModified() }.drop(7).forEach { check(it.delete()) }
        } else check(other.size < 100)
        val cipher = Cipher.getInstance("AES/GCM/NoPadding")
        cipher.init(Cipher.ENCRYPT_MODE, key())
        cipher.updateAAD(file.name.toByteArray())
        val sealed = cipher.iv + cipher.doFinal(plain)
        val atomic = AtomicFile(file)
        val out = atomic.startWrite()
        try {
            out.write(sealed)
            atomic.finishWrite(out)
        } catch (e: Exception) {
            atomic.failWrite(out)
            throw e
        }
    }

    private suspend fun <T> serialized(ticket: Long, block: () -> T): T? = withContext(Dispatchers.IO) {
        lock.withLock { if (ticket == epoch) block() else null }
    }

    suspend fun clear(ticket: Long) = withContext(Dispatchers.IO) {
        lock.withLock {
            if (epoch < ticket) {
                epoch = ticket
                store().deleteEntry(alias)
                directory.deleteRecursively()
            }
        }
    }

    suspend fun snapshot(pr: GitHubPullSummary, login: String, ticket: Long) = serialized(ticket) {
        read(file(pr, login, "patch"), 4 shl 20)?.let { SheprdJson.decodeFromString<ReviewSnapshot>(it) }
    }

    suspend fun remember(item: ReviewSnapshot, login: String, ticket: Long) = serialized(ticket) {
        write(file(item.target, login, "patch"), SheprdJson.encodeToString(item), 4 shl 20)
    }

    suspend fun load(review: HostedReview, ticket: Long) = serialized(ticket) {
        read(file(review.target, review.login, "draft"), 512 shl 10)
            ?.let { SheprdJson.decodeFromString<ReviewDraft>(it).reconcile(review) }
    }

    suspend fun save(review: HostedReview, draft: ReviewDraft, ticket: Long) = serialized(ticket) {
        val file = file(review.target, review.login, "draft")
        if (draft.empty) AtomicFile(file).delete()
        else write(file, SheprdJson.encodeToString(draft), 512 shl 10)
    }
}
