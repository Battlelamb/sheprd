package org.sheprd.remote.vault

import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.NonCancellable
import kotlinx.coroutines.CoroutineDispatcher
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import kotlinx.coroutines.withContext
import org.sheprd.remote.data.FleetController
import org.sheprd.vault.VaultKey
import org.sheprd.vault.SecretValue
import org.sheprd.vault.VaultCryptoException
import org.sheprd.vault.VaultDraft
import org.sheprd.vault.VaultEdits
import org.sheprd.vault.VaultFile
import org.sheprd.vault.VaultInvalidException
import org.sheprd.vault.VaultProblem
import org.sheprd.vault.VaultRules

sealed interface VaultPhase {
    data object Loading : VaultPhase

    /** No vault on this phone yet. */
    data object Absent : VaultPhase

    data object Ready : VaultPhase

    /** The key is gone; [names] are the secrets that were held, listed so they can be rotated. */
    data class Invalidated(val names: List<String>) : VaultPhase

    /** The vault file could not be read. */
    data class Broken(val message: String) : VaultPhase
}

/** The action in flight; at most one at a time. [id] is the record it concerns. */
data class VaultBusy(val action: Action, val id: String? = null) {
    enum class Action { CREATING, SAVING, DELETING, REVEALING, RESETTING }
}

sealed interface VaultFailure {
    data class NoStrongBiometric(val canEnroll: Boolean) : VaultFailure

    data class Invalid(val problems: Set<VaultProblem>) : VaultFailure

    data class Message(val text: String) : VaultFailure
}

data class VaultUiState(
    val phase: VaultPhase = VaultPhase.Loading,
    val file: VaultFile = VaultFile(),
    val busy: VaultBusy? = null,
    val failure: VaultFailure? = null,
)

/**
 * Owns the vault's state and runs each user action: every action marks itself busy
 * before its first suspension, so the screen responds on the next frame, and ends
 * with the result or a failure in place.
 */
class VaultController(
    private val keys: VaultKeys,
    private val storage: VaultStorage,
    private val scope: CoroutineScope,
    private val io: CoroutineDispatcher = Dispatchers.IO,
    private val clock: () -> Long = { System.currentTimeMillis() / 1000 },
) {
    private val mutableState = MutableStateFlow(VaultUiState())
    val state: StateFlow<VaultUiState> = mutableState.asStateFlow()

    /** Orders loads with changes, so a load that read the file before a save never replaces what the save wrote. */
    private val order = Mutex()

    fun load() {
        scope.launch { order.withLock { read() } }
    }

    private suspend fun read() {
        val phase = try {
            val (keyState, file) = withContext(io) { keys.state() to (storage.load() ?: VaultFile()) }
            mutableState.update { it.copy(file = file) }
            when (keyState) {
                VaultKeyState.PRESENT -> VaultPhase.Ready
                // A file with records but no key means the key is lost.
                VaultKeyState.ABSENT -> if (file.entries.isEmpty()) VaultPhase.Absent else invalidated(file)
                VaultKeyState.INVALIDATED -> invalidated(file)
            }
        } catch (e: VaultStorageException) {
            VaultPhase.Broken(e.message ?: "The vault could not be read.")
        }
        mutableState.update { it.copy(phase = phase) }
    }

    fun clearFailure() = mutableState.update { it.copy(failure = null) }

    /** Makes the vault key for an empty vault; refused in any other phase, as it replaces the key and file. */
    fun create(authorizer: VaultAuthorizer) {
        val current = state.value
        if (current.phase != VaultPhase.Absent || current.file.entries.isNotEmpty()) return
        if (!begin(VaultBusy(VaultBusy.Action.CREATING))) return
        scope.launch {
            perform {
                keys.create(authorizer)
                withContext(io) { storage.save(VaultFile()) }
                mutableState.update { it.copy(phase = VaultPhase.Ready, file = VaultFile()) }
            }
        }
    }

    /** Saves [draft] as a new record when [editingId] is null, else over that record; [onSaved] runs on success. */
    fun save(editingId: String?, draft: VaultDraft, authorizer: VaultAuthorizer, onSaved: () -> Unit = {}) {
        val clean = draft.normalized()
        val problems = VaultRules.problems(clean, state.value.file, editingId)
        if (problems.isNotEmpty()) {
            mutableState.update { it.copy(failure = VaultFailure.Invalid(problems)) }
            return
        }
        if (!begin(VaultBusy(VaultBusy.Action.SAVING, editingId))) return
        scope.launch {
            perform {
                val file = state.value.file
                val now = clock()
                val next = if (VaultEdits.needsKey(file, clean, editingId)) {
                    keys.withKey(authorizer, VaultPurpose.SAVE) { key ->
                        if (editingId == null) VaultEdits.add(file, clean, key, now) else VaultEdits.update(file, editingId, clean, key, now)
                    }
                } else {
                    VaultEdits.update(file, requireNotNull(editingId), clean, key = null, now = now)
                }
                withContext(io) { storage.save(next) }
                mutableState.update { it.copy(file = next) }
                onSaved()
            }
        }
    }

    fun delete(id: String, onDeleted: () -> Unit = {}) {
        if (!begin(VaultBusy(VaultBusy.Action.DELETING, id))) return
        scope.launch {
            perform {
                val next = VaultEdits.delete(state.value.file, id)
                withContext(io) { storage.save(next) }
                mutableState.update { it.copy(file = next) }
                onDeleted()
            }
        }
    }

    /** Opens record [id] with one prompt and hands the value to [onRevealed]; the caller hides it again. */
    fun reveal(id: String, authorizer: VaultAuthorizer, onRevealed: (SecretValue) -> Unit) {
        if (!begin(VaultBusy(VaultBusy.Action.REVEALING, id))) return
        scope.launch {
            perform {
                val file = state.value.file
                val value = keys.withKey(authorizer, VaultPurpose.VIEW) { key -> VaultEdits.open(file, id, key) }
                onRevealed(value)
            }
        }
    }

    /**
     * Opens record [id] with one prompt for a delivery and returns its value, which the
     * caller keeps only in memory. Throws [VaultAccessException] (including
     * [VaultAccessException.Cancelled]), [VaultCryptoException], or [NoSuchElementException];
     * a lost key also moves the vault to [VaultPhase.Invalidated].
     */
    suspend fun openForDelivery(id: String, authorizer: VaultAuthorizer): SecretValue = order.withLock {
        val file = state.value.file
        if (file.entry(id)?.canSend != true) throw NoSuchElementException()
        try {
            keys.withKey(authorizer, VaultPurpose.DELIVER) { key -> VaultEdits.open(file, id, key) }
        } catch (e: VaultAccessException.KeyInvalidated) {
            mutableState.update { it.copy(phase = invalidated(it.file)) }
            throw e
        }
    }

    /**
     * Adds [draft] as a new record with one prompt, for a value typed once and then
     * delivered. Throws [VaultInvalidException] when it cannot be saved (a taken name, for
     * one), and what [openForDelivery] throws.
     */
    suspend fun addDelivered(draft: VaultDraft, authorizer: VaultAuthorizer) {
        val clean = draft.normalized()
        order.withLock {
            if (state.value.phase != VaultPhase.Ready) throw VaultAccessException.Unavailable("The vault is not set up on this phone.")
            val problems = VaultRules.problems(clean, state.value.file, editingId = null)
            if (problems.isNotEmpty()) throw VaultInvalidException(problems)
            val next = try {
                keys.withKey(authorizer, VaultPurpose.SAVE) { key -> VaultEdits.add(state.value.file, clean, key, clock()) }
            } catch (e: VaultAccessException.KeyInvalidated) {
                mutableState.update { it.copy(phase = invalidated(it.file)) }
                throw e
            }
            withContext(io) { storage.save(next) }
            mutableState.update { it.copy(file = next) }
        }
    }

    /** The calling screen owns cancellation. Never retain a clear value between requests. */
    internal suspend fun runBatch(
        jobs: List<VaultDestination>,
        fleet: FleetController,
        authorizer: VaultAuthorizer,
        report: (Int, VaultResult) -> Unit,
    ) = order.withLock {
        if (state.value.phase != VaultPhase.Ready || jobs.isEmpty()) return@withLock
        val batchKey = try {
            keys.withKey(authorizer, VaultPurpose.DELIVER) { key -> key.withBytes { VaultKey(it) } }
        } catch (e: VaultAccessException.KeyInvalidated) {
            mutableState.update { it.copy(phase = invalidated(it.file)) }
            throw e
        }
        batchKey.use { key ->
            jobs.forEachIndexed { index, job ->
                report(index, VaultResult.SENDING)
                val file = state.value.file
                val result = try {
                    job.send(fleet, file, key, clock().toULong()) { record ->
                        val next = file.copy(entries = file.entries.map { entry ->
                            if (entry.id == record.entryId) entry.record(record) else entry
                        })
                        // Once a receipt arrived, finish its local commit even on pause.
                        withContext(NonCancellable + io) {
                            storage.save(next)
                            mutableState.update { it.copy(file = next) }
                        }
                    }
                } catch (e: CancellationException) {
                    throw e
                } catch (_: Exception) {
                    VaultResult.FAILED
                }
                report(index, result)
            }
        }
    }

    /** Deletes the vault and its key. Used after the key was invalidated, or to start over. */
    fun reset() {
        if (!begin(VaultBusy(VaultBusy.Action.RESETTING))) return
        scope.launch {
            perform {
                withContext(io) {
                    storage.delete()
                    keys.reset()
                }
                mutableState.update { it.copy(phase = VaultPhase.Absent, file = VaultFile()) }
            }
        }
    }

    private fun begin(busy: VaultBusy): Boolean {
        var started = false
        mutableState.update {
            if (it.busy != null) {
                it
            } else {
                started = true
                it.copy(busy = busy, failure = null)
            }
        }
        return started
    }

    /** Runs one action body and always ends the busy state, with its failure if any. */
    private suspend fun perform(body: suspend () -> Unit) {
        val failure: VaultFailure? = try {
            order.withLock { body() }
            null
        } catch (e: VaultAccessException.Cancelled) {
            null
        } catch (e: VaultAccessException.NoStrongBiometric) {
            VaultFailure.NoStrongBiometric(e.canEnroll)
        } catch (e: VaultAccessException.KeyInvalidated) {
            mutableState.update { it.copy(phase = invalidated(it.file)) }
            null
        } catch (e: VaultInvalidException) {
            VaultFailure.Invalid(e.problems)
        } catch (e: VaultAccessException.Unavailable) {
            VaultFailure.Message(e.message ?: "The vault key is unavailable.")
        } catch (e: VaultStorageException) {
            VaultFailure.Message(e.message ?: "The vault could not be saved.")
        } catch (e: VaultCryptoException) {
            VaultFailure.Message("A sealed value did not open. The vault file may be damaged.")
        } catch (e: NoSuchElementException) {
            VaultFailure.Message("This secret is no longer in the vault.")
        }
        mutableState.update { it.copy(busy = null, failure = failure) }
    }

    private fun invalidated(file: VaultFile) = VaultPhase.Invalidated(file.entries.map { it.name }.sorted())
}
