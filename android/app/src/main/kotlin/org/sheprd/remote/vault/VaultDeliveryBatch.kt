package org.sheprd.remote.vault

import kotlinx.coroutines.currentCoroutineContext
import kotlinx.coroutines.ensureActive
import org.sheprd.remote.data.FleetController
import org.sheprd.remote.data.MachineLinkState
import org.sheprd.vault.SecretValue
import org.sheprd.vault.VaultDeliverItem
import org.sheprd.vault.VaultDeliverRequest
import org.sheprd.vault.VaultDeliverResponse
import org.sheprd.vault.VaultDeliverStatus
import org.sheprd.vault.VaultDelivery
import org.sheprd.vault.VaultEdits
import org.sheprd.vault.VaultFile
import org.sheprd.vault.VaultKey
import org.sheprd.vault.VaultRefusal
import org.sheprd.vault.VaultRemoveItem
import org.sheprd.vault.VaultRemoveRequest
import org.sheprd.vault.VaultRemoveStatus
import org.sheprd.vault.VaultTarget

enum class VaultResult(val title: String) {
    WAITING("Pending"),
    SENDING("Sending…"),
    WRITTEN("Written"),
    REMOVED("Removed"),
    SUPERSEDED("Newer copy kept"),
    SKIPPED("Skipped · check scope or pairing"),
    REFUSED("Refused"),
    FAILED("Couldn’t confirm delivery"),
}

internal data class VaultDestination(
    val id: String,
    val device: String,
    val pin: String,
    val previous: VaultDelivery? = null,
    val remove: Boolean = false,
) {
    suspend fun send(
        fleet: FleetController,
        file: VaultFile,
        key: VaultKey,
        now: ULong,
        save: suspend (VaultDelivery) -> Unit,
    ): VaultResult {
        val entry = file.entry(id) ?: return VaultResult.SKIPPED
        if (previous != null) {
            if (previous.entryId != id || previous.computer != device || previous.target.workspace != null ||
                previous.state != VaultDelivery.State.WRITTEN || previous.generation <= 0 || previous !in entry.deliveries
            ) return VaultResult.SKIPPED
        }
        val machine = fleet.state.value.machines.firstOrNull { it.computer.device == device }
        if (machine?.status != MachineLinkState.ONLINE || machine.computer.fingerprint.hex != pin) return VaultResult.SKIPPED
        val (client, bearer) = fleet.sessionFor(device)
        if (client.fingerprint.hex != pin) return VaultResult.SKIPPED
        currentCoroutineContext().ensureActive()
        val name = previous?.name ?: entry.name
        val dest = previous?.dest ?: "env"
        val target = VaultTarget.computer()
        if (remove) {
            val record = previous ?: return VaultResult.SKIPPED
            val item = VaultRemoveItem(name, target, dest, record.generation)
            val receipt = client.vaultRemove(VaultRemoveRequest(listOf(item)), bearer).receipts.single()
            if (receipt.name != name || receipt.status == VaultRemoveStatus.UNKNOWN) return VaultResult.FAILED
            save(record.copy(state = VaultDelivery.State.REMOVED, at = now, receipt = null))
            return if (receipt.status == VaultRemoveStatus.SUPERSEDED) VaultResult.SUPERSEDED else VaultResult.REMOVED
        }
        if (!entry.allowsComputer(device) || (previous == null && !entry.deployable)) return VaultResult.SKIPPED
        if (previous != null) {
            // Avoid sending a known stale update, even to older daemons.
            // The write itself checks expected_generation to catch races.
            val held = client.vaultHeld(bearer).held
            if (held.none { it.name == name && it.target == target && it.dest == dest && it.generation == previous.generation }) {
                return VaultResult.SUPERSEDED
            }
        }
        currentCoroutineContext().ensureActive()
        return write(name, dest, VaultEdits.open(file, id, key), now, save) { client.vaultDeliver(it, bearer) }
    }

    internal suspend fun write(
        name: String,
        dest: String,
        value: SecretValue,
        now: ULong,
        save: suspend (VaultDelivery) -> Unit,
        deliver: suspend (VaultDeliverRequest) -> VaultDeliverResponse,
    ): VaultResult {
        val item = VaultDeliverItem(name, value.text, VaultTarget.computer(), dest, expectedGeneration = previous?.generation)
        val receipt = deliver(VaultDeliverRequest(listOf(item))).receipts.single()
        if (receipt.name != name) return VaultResult.FAILED
        if (receipt.status == VaultDeliverStatus.REFUSED) {
            return if (receipt.reason == VaultRefusal.SUPERSEDED) VaultResult.SUPERSEDED else VaultResult.REFUSED
        }
        val generation = receipt.generation ?: return VaultResult.FAILED
        if (receipt.status != VaultDeliverStatus.WRITTEN || generation <= (previous?.generation ?: 0L)) return VaultResult.FAILED
        save(
            VaultDelivery(
                id, device, VaultDelivery.Target(), dest, generation, VaultDelivery.State.WRITTEN, now,
                name = name, fingerprint = pin,
            ),
        )
        return VaultResult.WRITTEN
    }
}
