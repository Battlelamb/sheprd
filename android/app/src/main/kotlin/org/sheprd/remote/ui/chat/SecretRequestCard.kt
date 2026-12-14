package org.sheprd.remote.ui.chat

import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.height
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.ModalBottomSheet
import androidx.compose.material3.ModalBottomSheetProperties
import androidx.compose.material3.rememberModalBottomSheetState
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.unit.dp
import androidx.compose.ui.window.SecureFlagPolicy
import androidx.fragment.app.FragmentActivity
import kotlinx.coroutines.MainScope
import org.sheprd.model.AgentInteraction
import org.sheprd.model.Home
import org.sheprd.model.InteractionDirective
import org.sheprd.model.InteractionPayload
import org.sheprd.model.PaneKey
import org.sheprd.remote.SheprdApp
import org.sheprd.remote.data.FleetController
import org.sheprd.remote.ui.settings.vault.SecureWindowEffect
import org.sheprd.remote.vault.FleetVaultDaemon
import org.sheprd.remote.vault.SecretCardPhase
import org.sheprd.remote.vault.SecretRequestModel
import org.sheprd.remote.vault.VaultAccessException
import org.sheprd.remote.vault.VaultAuthorizer
import org.sheprd.remote.vault.VaultBiometric
import org.sheprd.remote.vault.VaultController
import org.sheprd.remote.vault.VaultPhase
import org.sheprd.vault.SecretValue
import org.sheprd.vault.VaultMatching

/** Which sheet the card has open. */
private enum class SecretSheet { CHOOSE, ENTER }

/**
 * One model per card, kept while the chat scrolls so a write or refusal stays shown. The
 * transcript row is part of the key: a later request for the same secret is its own card.
 */
private object SecretCardModels {
    private data class Key(val device: String, val pane: String, val row: String, val key: String, val dest: String)

    private val scope = MainScope()
    private val models = object : LinkedHashMap<Key, SecretRequestModel>(16, 0.75f, true) {
        override fun removeEldestEntry(eldest: MutableMap.MutableEntry<Key, SecretRequestModel>): Boolean = size > 32
    }

    fun model(fleet: FleetController, vault: VaultController, pane: PaneKey, row: String, key: String, dest: String, requestId: String?): SecretRequestModel =
        synchronized(models) {
            models.getOrPut(Key(pane.device, pane.pane, row, key, dest)) {
                SecretRequestModel(pane.device, pane.pane, key, dest, FleetVaultDaemon(fleet), vault, scope, requestId)
            }
        }
}

/**
 * The card for a secret that `sheprd modal secret` asks for, which no transcript shows.
 * Once the computer no longer lists it as [asked], the card checks again, so one answered
 * elsewhere stops offering actions.
 */
@Composable
internal fun CommandSecretCard(
    fleet: FleetController,
    pane: PaneKey,
    secret: Home.Secret,
    activity: FragmentActivity?,
    appLockOn: Boolean,
    asked: Boolean,
) {
    val payload = InteractionPayload.Secret(secret.key, secret.dest, saveKeychain = false)
    val interaction = AgentInteraction(InteractionDirective.SECRET, secret.title, body = "", cue = null, payload = payload)
    SecretRequestCard(fleet, pane, "command:${secret.id}", interaction, payload, activity, appLockOn, requestId = secret.id, asked = asked)
}

/** The phone's answer to a `:::secret` block: the pending request from the chat's computer, and ways to fill it. */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
internal fun SecretRequestCard(
    fleet: FleetController,
    pane: PaneKey,
    row: String,
    interaction: AgentInteraction,
    secret: InteractionPayload.Secret,
    activity: FragmentActivity?,
    appLockOn: Boolean,
    requestId: String? = null,
    asked: Boolean = true,
) {
    val context = LocalContext.current
    val vault = remember { SheprdApp.from(context).vault }
    val model = remember(pane, row, secret.key, secret.dest) {
        SecretCardModels.model(fleet, vault, pane, row, secret.key, secret.dest, requestId)
    }
    val state by model.state.collectAsState()
    val vaultState by vault.state.collectAsState()
    val authorizer = remember(activity) {
        activity?.let(VaultBiometric::authorizer)
            ?: VaultAuthorizer { _, _ -> throw VaultAccessException.Unavailable("No window to prompt in") }
    }
    var sheet by remember { mutableStateOf<SecretSheet?>(null) }

    // Fetched again when a command's request closes, unless this phone's own write is showing.
    LaunchedEffect(model, asked) {
        if (vault.state.value.phase == VaultPhase.Loading) vault.load()
        model.refresh()
    }
    DisposableEffect(model) {
        model.shown()
        onDispose { model.forget() }
    }

    val request = (state.phase as? SecretCardPhase.Ready)?.request
    val vaultReady = vaultState.phase == VaultPhase.Ready
    val match = remember(request, vaultState.file, vaultReady) {
        if (request != null && vaultReady) VaultMatching.match(vaultState.file, request, pane.device) else null
    }

    SecretRequestCardContent(
        title = interaction.title,
        blockKey = secret.key,
        blockDest = secret.dest,
        state = state,
        match = match,
        canChoose = vaultReady && vaultState.file.entries.isNotEmpty(),
        onFill = { entry -> model.fillFromVault(entry.id, authorizer) },
        onChoose = { sheet = SecretSheet.CHOOSE },
        onEnterOnce = { sheet = SecretSheet.ENTER },
        onWriteAnyway = model::writeAnyway,
        onRetry = model::retry,
        onRefresh = model::refresh,
    )

    val open = sheet
    if (open == null || request == null) return
    // FLAG_SECURE on the chat's window and the sheet's own while a value can be typed or picked.
    SecureWindowEffect(activity, appLockOn)
    ModalBottomSheet(
        onDismissRequest = { sheet = null },
        sheetState = rememberModalBottomSheetState(skipPartiallyExpanded = true),
        properties = ModalBottomSheetProperties(securePolicy = SecureFlagPolicy.SecureOn),
    ) {
        when (open) {
            SecretSheet.CHOOSE -> {
                val choices = remember(vaultState.file, request) {
                    vaultState.file.entries
                        .map { VaultChoice(it, VaultMatching.mismatches(it, request, pane.device)) }
                        .sortedWith(compareBy({ it.mismatches.size }, { it.entry.name }))
                }
                ChooseFromVaultContent(request.key, choices) { entry ->
                    sheet = null
                    model.fillFromVault(entry.id, authorizer)
                }
            }
            SecretSheet.ENTER -> {
                var value by remember { mutableStateOf("") }
                var reveal by remember { mutableStateOf(false) }
                var save by remember { mutableStateOf(false) }
                EnterOnceContent(
                    key = request.key,
                    computer = request.computer,
                    value = value,
                    onValueChange = { value = it },
                    reveal = reveal,
                    onRevealChange = { reveal = it },
                    save = save,
                    onSaveChange = { save = it },
                    saveHint = if (vaultReady) null else "Set up the vault in Settings to save secrets.",
                    onSend = {
                        model.enterOnce(SecretValue(value), save && vaultReady, authorizer)
                        value = ""
                        sheet = null
                    },
                )
            }
        }
        Spacer(Modifier.height(24.dp))
    }
}
