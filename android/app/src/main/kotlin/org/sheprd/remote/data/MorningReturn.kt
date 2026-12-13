package org.sheprd.remote.data

import android.content.Context
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import kotlinx.serialization.encodeToString
import org.sheprd.model.MorningRecap
import org.sheprd.model.SheprdJson

internal fun FleetUiState.recapItems(onlineOnly: Boolean): List<MorningRecap.Item> =
    machines.flatMap { machine ->
        val home = machine.home
        if (home == null || (onlineOnly && machine.status != MachineLinkState.ONLINE)) emptyList()
        else home.workspaces.mapNotNull { ws -> ws.pullRequest?.let { MorningRecap.item(it, home.recapSeen) } }
    }

internal class MorningReturn(context: Context) {
    private val prefs = context.getSharedPreferences("morningReturn", Context.MODE_PRIVATE)
    var state by mutableStateOf(
        prefs.getString("state", null)?.let { text ->
            runCatching { SheprdJson.decodeFromString<MorningRecap>(text) }.getOrNull()
        } ?: MorningRecap(),
    )
        private set

    private fun update(next: MorningRecap) {
        if (next == state) return
        state = next
        prefs.edit().putString("state", SheprdJson.encodeToString(next)).apply()
    }

    private fun now() = System.currentTimeMillis() / 1000
    fun resume() = update(state.resume(now()))
    fun leave(fleet: FleetUiState) {
        if (!fleet.demoMode) update(state.leave(now(), fleet.recapItems(onlineOnly = false)))
    }
    fun present(items: List<MorningRecap.Item>, opened: Boolean = false) = update(state.present(items, opened))
    fun later() = update(state.later(now()))
}
