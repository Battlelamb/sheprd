package org.sheprd.remote.deploy

import android.content.SharedPreferences
import org.sheprd.remote.vault.VaultResult

/** The pinned destination and unconfirmed IDs survive process recreation.
 * Names are resolved from the open vault for display only. */
data class DeploySecrets(
    val selected: Set<String> = emptySet(),
    val device: String = "",
    val pin: String = "",
    val ids: List<String> = emptyList(),
    val results: Map<String, VaultResult> = emptyMap(),
    val busy: Boolean = false,
    val automatic: Boolean = true,
    val attempt: Int = 0,
    val options: Map<String, String> = emptyMap(),
    val online: Boolean = false,
    val computer: String = "",
) {
    val remaining get() = ids.filter { results[it] != VaultResult.WRITTEN }

    internal fun persist(preferences: SharedPreferences) {
        val pending = remaining.toSet()
        preferences.edit()
            .putStringSet("pending", pending)
            .putString("device", device.takeIf { pending.isNotEmpty() })
            .putString("pin", pin.takeIf { pending.isNotEmpty() })
            .apply()
    }

    companion object {
        internal fun restore(preferences: SharedPreferences) = DeploySecrets(
            selected = preferences.getStringSet("last", null).orEmpty().toSet(),
            device = preferences.getString("device", null).orEmpty(),
            pin = preferences.getString("pin", null).orEmpty(),
            ids = preferences.getStringSet("pending", null).orEmpty().toList(),
        )
    }
}
