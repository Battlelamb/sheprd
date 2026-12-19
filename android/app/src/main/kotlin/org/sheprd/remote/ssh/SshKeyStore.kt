package org.sheprd.remote.ssh

import android.content.Context
import android.security.keystore.KeyGenParameterSpec
import android.security.keystore.KeyProperties
import kotlinx.serialization.Serializable
import kotlinx.serialization.encodeToString
import org.sheprd.fleetlog.SshHostKeyInfo
import org.sheprd.model.SheprdJson
import java.io.File
import java.security.KeyStore
import javax.crypto.Cipher
import javax.crypto.KeyGenerator
import javax.crypto.SecretKey
import javax.crypto.spec.GCMParameterSpec

@Serializable
data class SavedSshKeyMeta(
    val algorithm: String,
    val publicKeyOpenssh: String,
    val fingerprintSha256: String,
)

/**
 * Persists the user's saved SSH private key encrypted with an Android Keystore
 * AES-256-GCM key, alongside non-secret key metadata, TOFU known-hosts pins,
 * and recent SSH target labels. Passwords are NEVER persisted here.
 */
class SshKeyStore(context: Context) {
    private val appContext = context.applicationContext
    private val keyFile = File(appContext.filesDir, "ssh_private_key.enc")
    private val prefs = appContext.getSharedPreferences("sheprd_ssh_installer", Context.MODE_PRIVATE)

    fun loadPrivateKey(): String? = runCatching {
        if (!keyFile.exists()) return null
        val blob = keyFile.readBytes()
        if (blob.size <= 12) return null
        val iv = blob.copyOfRange(0, 12)
        val ciphertext = blob.copyOfRange(12, blob.size)
        val cipher = Cipher.getInstance("AES/GCM/NoPadding")
        cipher.init(Cipher.DECRYPT_MODE, getOrCreateAesKey(), GCMParameterSpec(128, iv))
        String(cipher.doFinal(ciphertext), Charsets.UTF_8).trim().ifEmpty { null }
    }.getOrNull()

    fun savePrivateKey(privateKeyPem: String, meta: SavedSshKeyMeta) {
        val cipher = Cipher.getInstance("AES/GCM/NoPadding")
        cipher.init(Cipher.ENCRYPT_MODE, getOrCreateAesKey())
        val iv = cipher.iv
        val encrypted = cipher.doFinal(privateKeyPem.trim().toByteArray(Charsets.UTF_8))
        val tmp = File(keyFile.parentFile, "${keyFile.name}.tmp")
        tmp.writeBytes(iv + encrypted)
        tmp.renameTo(keyFile)
        prefs.edit().putString(KEY_META, SheprdJson.encodeToString(meta)).apply()
    }

    fun loadKeyMeta(): SavedSshKeyMeta? {
        if (!keyFile.exists()) return null
        val raw = prefs.getString(KEY_META, null) ?: return null
        return runCatching { SheprdJson.decodeFromString<SavedSshKeyMeta>(raw) }.getOrNull()
    }

    fun clearSavedKey() {
        runCatching { keyFile.delete() }
        prefs.edit().remove(KEY_META).apply()
    }

    fun loadKnownHosts(): Map<String, SshHostKeyInfo> {
        val raw = prefs.getString(KEY_KNOWN_HOSTS, null) ?: return emptyMap()
        return runCatching { SheprdJson.decodeFromString<Map<String, SshHostKeyInfo>>(raw) }
            .getOrDefault(emptyMap())
    }

    fun saveKnownHosts(hosts: Map<String, SshHostKeyInfo>) {
        prefs.edit().putString(KEY_KNOWN_HOSTS, SheprdJson.encodeToString(hosts)).apply()
    }

    fun loadRecentHosts(): List<String> {
        val raw = prefs.getString(KEY_RECENT_HOSTS, null) ?: return emptyList()
        return runCatching { SheprdJson.decodeFromString<List<String>>(raw) }.getOrDefault(emptyList())
    }

    fun saveRecentHosts(recent: List<String>) {
        prefs.edit().putString(KEY_RECENT_HOSTS, SheprdJson.encodeToString(recent)).apply()
    }

    private fun getOrCreateAesKey(): SecretKey {
        val ks = KeyStore.getInstance(ANDROID_KEYSTORE).apply { load(null) }
        (ks.getKey(KEY_ALIAS, null) as? SecretKey)?.let { return it }
        val gen = KeyGenerator.getInstance(KeyProperties.KEY_ALGORITHM_AES, ANDROID_KEYSTORE)
        gen.init(
            KeyGenParameterSpec.Builder(
                KEY_ALIAS,
                KeyProperties.PURPOSE_ENCRYPT or KeyProperties.PURPOSE_DECRYPT,
            )
                .setBlockModes(KeyProperties.BLOCK_MODE_GCM)
                .setEncryptionPaddings(KeyProperties.ENCRYPTION_PADDING_NONE)
                .setKeySize(256)
                .build(),
        )
        return gen.generateKey()
    }

    companion object {
        private const val ANDROID_KEYSTORE = "AndroidKeyStore"
        private const val KEY_ALIAS = "sheprd_ssh_private_key_aes"
        private const val KEY_META = "key_meta"
        private const val KEY_KNOWN_HOSTS = "known_hosts"
        private const val KEY_RECENT_HOSTS = "recent_hosts"
    }
}
