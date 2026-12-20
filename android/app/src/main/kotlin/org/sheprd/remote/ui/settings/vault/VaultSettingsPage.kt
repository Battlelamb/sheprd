package org.sheprd.remote.ui.settings.vault

import android.content.Context
import android.view.WindowManager
import androidx.activity.compose.BackHandler
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableLongStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.runtime.setValue
import androidx.compose.ui.platform.LocalContext
import androidx.fragment.app.FragmentActivity
import androidx.lifecycle.compose.LifecycleResumeEffect
import org.sheprd.remote.data.MachineState
import org.sheprd.remote.vault.VaultAccessException
import org.sheprd.remote.vault.VaultAuthorizer
import org.sheprd.remote.vault.VaultBiometric
import org.sheprd.remote.vault.VaultController
import org.sheprd.remote.vault.VaultPhase

/** A paired computer as the scope picker shows it. */
internal data class VaultComputer(val device: String, val name: String)

/** Which record the editor shows; [id] is null for a new one. */
internal data class VaultEditTarget(val id: String?)

/**
 * Settings > Vault: the list, and the editor over it. Hides the window from
 * screenshots and Recents (FLAG_SECURE) while shown.
 */
@Composable
internal fun VaultSettingsPage(
    controller: VaultController,
    activity: FragmentActivity?,
    machines: List<MachineState>,
    appLockOn: Boolean,
) {
    val context = LocalContext.current
    val state by controller.state.collectAsState()
    val prefs = remember(context) { context.getSharedPreferences("vault.sync", Context.MODE_PRIVATE) }
    var syncEnabled by remember { mutableStateOf(prefs.getBoolean("enabled", false)) }
    var editing by remember { mutableStateOf<VaultEditTarget?>(null) }
    var availability by remember { mutableStateOf(VaultBiometric.availability(context)) }
    var nowSeconds by remember { mutableLongStateOf(System.currentTimeMillis() / 1000) }
    val computers = remember(machines) { machines.map { VaultComputer(it.computer.device, it.computer.name) } }
    val authorizer = remember(activity) {
        activity?.let(VaultBiometric::authorizer)
            ?: VaultAuthorizer { _, _ -> throw VaultAccessException.Unavailable("No window to prompt in") }
    }

    SecureWindowEffect(activity, appLockOn)
    // Coming back from Android Settings: enrollment may have changed, and with it the key.
    LifecycleResumeEffect(controller) {
        availability = VaultBiometric.availability(context)
        nowSeconds = System.currentTimeMillis() / 1000
        if (state.busy == null) controller.load()
        onPauseOrDispose { }
    }
    BackHandler(enabled = editing != null) { editing = null }
    LaunchedEffect(state.phase) {
        if (state.phase !is VaultPhase.Ready) editing = null
    }

    val target = editing
    if (target == null) {
        VaultListContent(
            state = state,
            availability = availability,
            computers = computers,
            nowSeconds = nowSeconds,
            onCreate = { controller.create(authorizer) },
            onAdd = {
                controller.clearFailure()
                editing = VaultEditTarget(id = null)
            },
            onOpen = { id ->
                controller.clearFailure()
                editing = VaultEditTarget(id)
            },
            onEnroll = { context.startActivity(VaultBiometric.enrollIntent()) },
            onReset = { controller.reset() },
            onDismissFailure = controller::clearFailure,
            syncEnabled = syncEnabled,
            syncSection = {
                VaultSyncSettings(syncEnabled) {
                    syncEnabled = it
                    prefs.edit().putBoolean("enabled", it).apply()
                }
            },
        )
    } else {
        VaultEditor(
            entry = target.id?.let(state.file::entry),
            state = state,
            computers = computers,
            onSave = { draft -> controller.save(target.id, draft, authorizer) { editing = null } },
            onDelete = { id -> controller.delete(id) { editing = null } },
            onReveal = { id, onRevealed -> controller.reveal(id, authorizer, onRevealed) },
            onEnroll = { context.startActivity(VaultBiometric.enrollIntent()) },
            onClose = { editing = null },
            locations = { entry, saved ->
                VaultLocations(entry, controller, authorizer, syncEnabled, saved && state.busy == null)
            },
        )
    }
}

/** Sets FLAG_SECURE while shown; clears it on leaving unless the app lock keeps it on. */
@Composable
internal fun SecureWindowEffect(activity: FragmentActivity?, appLockOn: Boolean) {
    val keepSecure by rememberUpdatedState(appLockOn)
    DisposableEffect(activity) {
        val window = activity?.window
        window?.addFlags(WindowManager.LayoutParams.FLAG_SECURE)
        onDispose {
            if (!keepSecure) window?.clearFlags(WindowManager.LayoutParams.FLAG_SECURE)
        }
    }
}
