package org.sheprd.remote.vault

import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
import org.sheprd.vault.SecretValue
import org.sheprd.vault.VaultCryptoException
import org.sheprd.vault.VaultDeliverItem
import org.sheprd.vault.VaultDeliverStatus
import org.sheprd.vault.VaultDraft
import org.sheprd.vault.VaultInvalidException
import org.sheprd.vault.VaultMatching
import org.sheprd.vault.VaultProblem
import org.sheprd.vault.VaultRefusal
import org.sheprd.vault.VaultRequest
import org.sheprd.vault.VaultScope
import org.sheprd.vault.VaultWording

/** What a `:::secret` card knows about the request it stands for. */
sealed interface SecretCardPhase {
    data object Loading : SecretCardPhase

    data object Offline : SecretCardPhase

    /** The computer's daemon predates the vault routes. */
    data object Unsupported : SecretCardPhase

    /** No such request is pending: it was answered elsewhere, or withdrawn. */
    data object Answered : SecretCardPhase

    data class Failed(val message: String) : SecretCardPhase

    /** The pending request, as the daemon parsed it. */
    data class Ready(val request: VaultRequest) : SecretCardPhase
}

/** The step in flight; at most one at a time. */
enum class SecretCardStep { OPENING, SENDING, SAVING }

sealed interface SecretCardOutcome {
    /** [text] is "Written to .env.local"; [saveNote] says whether "Save to vault" worked. */
    data class Written(val text: String, val saveNote: String? = null) : SecretCardOutcome

    data class Refused(val reason: VaultRefusal?, val text: String, val canWriteAnyway: Boolean) : SecretCardOutcome

    data class Error(val text: String, val canRetry: Boolean) : SecretCardOutcome
}

data class SecretCardState(
    val phase: SecretCardPhase = SecretCardPhase.Loading,
    val step: SecretCardStep? = null,
    val outcome: SecretCardOutcome? = null,
) {
    /** Whether the card still offers ways to answer. */
    val answerable: Boolean
        get() = phase is SecretCardPhase.Ready && step == null && outcome !is SecretCardOutcome.Written
}

/**
 * Answers one pending secret request on computer [device] from the card for a
 * `:::secret` block in [pane] asking for [key] at [dest], or for the command's request
 * [requestId]. Every action marks its
 * step before its first suspension, so the card responds on the next frame. A value
 * stays only in memory, and only while a retry or "Write anyway" may need it.
 */
class SecretRequestModel(
    private val device: String,
    private val pane: String,
    private val key: String,
    private val dest: String,
    private val daemon: VaultDaemon,
    private val vault: VaultController,
    private val scope: CoroutineScope,
    private val requestId: String? = null,
) {
    private val mutableState = MutableStateFlow(SecretCardState())
    val state: StateFlow<SecretCardState> = mutableState.asStateFlow()

    private class Pending(val value: SecretValue, val save: Boolean, val authorizer: VaultAuthorizer, var allowTracked: Boolean = false)

    private var pending: Pending? = null
    private var refreshing = false
    private var onScreen = true

    /** Fetches the computer's pending requests and finds this card's. Skipped while a step runs or after a write. */
    fun refresh() {
        val current = state.value
        if (refreshing || current.step != null || current.outcome is SecretCardOutcome.Written) return
        refreshing = true
        if (current.phase !is SecretCardPhase.Ready) mutableState.update { it.copy(phase = SecretCardPhase.Loading) }
        scope.launch {
            val phase = try {
                VaultMatching.request(daemon.requests(device), pane, key, dest, requestId)
                    ?.let { SecretCardPhase.Ready(it) }
                    ?: SecretCardPhase.Answered
            } catch (e: VaultDaemonException) {
                phaseFor(e)
            } finally {
                refreshing = false
            }
            mutableState.update {
                when {
                    it.step != null || it.outcome is SecretCardOutcome.Written -> it
                    phase is SecretCardPhase.Ready -> it.copy(phase = phase)
                    else -> {
                        pending = null
                        it.copy(phase = phase, outcome = null)
                    }
                }
            }
        }
    }

    /** "Fill from vault" or a pick from "Choose from vault…": one biometric prompt, then the delivery. */
    fun fillFromVault(entryId: String, authorizer: VaultAuthorizer) {
        val request = readyRequest() ?: return
        if (!begin(SecretCardStep.OPENING)) return
        scope.launch {
            val value = try {
                vault.openForDelivery(entryId, authorizer)
            } catch (e: VaultAccessException.Cancelled) {
                finish(null)
                return@launch
            } catch (e: VaultAccessException) {
                finish(SecretCardOutcome.Error(accessText(e), canRetry = false))
                return@launch
            } catch (e: VaultCryptoException) {
                finish(SecretCardOutcome.Error("A sealed value did not open. The vault file may be damaged.", canRetry = false))
                return@launch
            } catch (e: NoSuchElementException) {
                finish(SecretCardOutcome.Error("This secret is no longer in the vault.", canRetry = false))
                return@launch
            }
            val next = Pending(value, save = false, authorizer = authorizer)
            pending = next
            deliver(request, next)
        }
    }

    /** "Enter once": sends [value]; with [save], adds it to the vault after a successful write. */
    fun enterOnce(value: SecretValue, save: Boolean, authorizer: VaultAuthorizer) {
        val request = readyRequest() ?: return
        if (value.text.isEmpty() || !begin(SecretCardStep.SENDING)) return
        val next = Pending(value, save, authorizer)
        pending = next
        scope.launch { deliver(request, next) }
    }

    /** Resends the refused value with `allow_tracked`, after a `not_ignored` refusal. */
    fun writeAnyway() {
        val refused = state.value.outcome as? SecretCardOutcome.Refused ?: return
        if (refused.reason != VaultRefusal.NOT_IGNORED) return
        resend(allowTracked = true)
    }

    /** Sends the kept value again after the computer could not be reached. */
    fun retry() {
        val failed = state.value.outcome as? SecretCardOutcome.Error ?: return
        if (!failed.canRetry) return
        resend(allowTracked = pending?.allowTracked ?: false)
    }

    /** The card is on screen: a failed step may keep its value for a retry again. */
    fun shown() {
        onScreen = true
    }

    /** Drops a kept value when the card leaves the screen: now, or as the step in flight ends. */
    fun forget() {
        onScreen = false
        if (state.value.step == null) drop()
    }

    private fun drop() {
        pending = null
        mutableState.update { it.copy(outcome = withoutResend(it.outcome)) }
    }

    /** [outcome] with no way to send the value again, as it is gone. */
    private fun withoutResend(outcome: SecretCardOutcome?): SecretCardOutcome? = when (outcome) {
        is SecretCardOutcome.Refused -> outcome.copy(canWriteAnyway = false)
        is SecretCardOutcome.Error -> outcome.copy(canRetry = false)
        else -> outcome
    }

    private fun resend(allowTracked: Boolean) {
        val request = readyRequest() ?: return
        val kept = pending ?: return
        if (!begin(SecretCardStep.SENDING)) return
        kept.allowTracked = allowTracked
        scope.launch { deliver(request, kept) }
    }

    private suspend fun deliver(request: VaultRequest, kept: Pending) {
        mutableState.update { it.copy(step = SecretCardStep.SENDING) }
        val item = VaultDeliverItem(
            name = request.key,
            value = kept.value.text,
            target = request.target,
            dest = request.dest,
            request = request.id,
            allowTracked = kept.allowTracked,
        )
        val receipt = try {
            daemon.deliver(device, listOf(item)).firstOrNull()
        } catch (e: VaultDaemonException.Unsupported) {
            pending = null
            mutableState.update { SecretCardState(phase = SecretCardPhase.Unsupported) }
            return
        } catch (e: VaultDaemonException.Offline) {
            finish(SecretCardOutcome.Error("Couldn't reach ${computerName(request)}. Nothing was written.", canRetry = true))
            return
        } catch (e: VaultDaemonException.Failed) {
            finish(SecretCardOutcome.Error(e.message ?: "The computer refused the delivery.", canRetry = true))
            return
        }
        when {
            receipt == null -> finish(SecretCardOutcome.Error("The computer sent no receipt.", canRetry = true))
            receipt.status == VaultDeliverStatus.WRITTEN -> written(request, kept)
            receipt.status == VaultDeliverStatus.REFUSED && receipt.reason == VaultRefusal.UNKNOWN_REQUEST -> {
                pending = null
                mutableState.update { SecretCardState(phase = SecretCardPhase.Answered) }
            }
            receipt.status == VaultDeliverStatus.REFUSED -> {
                val canWriteAnyway = receipt.reason == VaultRefusal.NOT_IGNORED && !kept.allowTracked
                if (!canWriteAnyway) pending = null
                finish(SecretCardOutcome.Refused(receipt.reason, VaultWording.refusal(receipt.reason), canWriteAnyway))
            }
            else -> {
                pending = null
                finish(SecretCardOutcome.Error("The computer's answer was not understood. Check the file there.", canRetry = false))
            }
        }
    }

    private suspend fun written(request: VaultRequest, kept: Pending) {
        pending = null
        val text = VaultWording.written(request.dest)
        if (!kept.save) {
            finish(SecretCardOutcome.Written(text))
            return
        }
        mutableState.update { it.copy(step = SecretCardStep.SAVING, outcome = SecretCardOutcome.Written(text)) }
        val draft = VaultDraft(
            name = request.key,
            scope = VaultScope(computers = listOf(device), repositories = listOfNotNull(request.repository?.trim()?.takeIf(String::isNotEmpty))),
            value = kept.value,
        )
        val note = try {
            vault.addDelivered(draft, kept.authorizer)
            "Saved to the vault as ${request.key}."
        } catch (e: VaultAccessException.Cancelled) {
            "Not saved to the vault."
        } catch (e: VaultInvalidException) {
            if (VaultProblem.NAME_TAKEN in e.problems) {
                "Not saved: the vault already has a secret named ${request.key}."
            } else {
                "Not saved: the vault refused this value."
            }
        } catch (e: VaultAccessException) {
            "Not saved to the vault. ${accessText(e)}"
        } catch (e: VaultStorageException) {
            "Not saved to the vault: it could not be written."
        }
        finish(SecretCardOutcome.Written(text, note))
    }

    private fun readyRequest(): VaultRequest? = (state.value.phase as? SecretCardPhase.Ready)?.request

    private fun begin(step: SecretCardStep): Boolean {
        var started = false
        mutableState.update {
            if (it.step != null || it.outcome is SecretCardOutcome.Written) {
                it
            } else {
                started = true
                it.copy(step = step, outcome = null)
            }
        }
        return started
    }

    private fun finish(outcome: SecretCardOutcome?) {
        mutableState.update { it.copy(step = null, outcome = outcome) }
        if (!onScreen) drop()
    }

    private fun computerName(request: VaultRequest) = request.computer.ifBlank { "the computer" }

    private fun phaseFor(e: VaultDaemonException): SecretCardPhase = when (e) {
        is VaultDaemonException.Unsupported -> SecretCardPhase.Unsupported
        is VaultDaemonException.Offline -> SecretCardPhase.Offline
        is VaultDaemonException.Failed -> SecretCardPhase.Failed(e.message ?: "The computer's requests could not be read.")
    }

    private fun accessText(e: VaultAccessException): String = when (e) {
        is VaultAccessException.NoStrongBiometric ->
            if (e.canEnroll) "Enroll a fingerprint or face in Android Settings to open the vault." else "This phone has no strong biometric for the vault."
        is VaultAccessException.KeyInvalidated -> "The vault key was lost when biometrics changed. Open Settings > Vault."
        is VaultAccessException.Cancelled -> "Cancelled."
        is VaultAccessException.Unavailable -> e.message ?: "The vault key is unavailable."
    }
}
