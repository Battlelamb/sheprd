package org.sheprd.remote.vault

import kotlinx.coroutines.test.runTest
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Test
import org.sheprd.vault.SecretValue
import org.sheprd.vault.VaultDeliverReceipt
import org.sheprd.vault.VaultDeliverResponse
import org.sheprd.vault.VaultDeliverStatus
import org.sheprd.vault.VaultDelivery
import org.sheprd.vault.VaultRefusal

class VaultDeliveryBatchTests {
    private val previous = VaultDelivery(
        "id", "vm", VaultDelivery.Target(), "env", 7, VaultDelivery.State.WRITTEN, 1uL,
        name = "K", fingerprint = "pin",
    )

    @Test
    fun concurrentWriteIsReportedAsSupersededWithoutSaving() = runTest {
        val job = VaultDestination("id", "vm", "pin", previous)
        val result = job.write("K", "env", SecretValue("example"), 2uL, { error("Refusal saved") }) { request ->
            assertEquals(previous.generation, request.items.single().expectedGeneration)
            val receipt = VaultDeliverReceipt("K", VaultDeliverStatus.REFUSED, reason = VaultRefusal.SUPERSEDED)
            VaultDeliverResponse(listOf(receipt))
        }
        assertEquals(VaultResult.SUPERSEDED, result)
    }

    @Test
    fun firstDeliveryHasNoPreconditionAndSavesTheReceipt() = runTest {
        val job = VaultDestination("id", "vm", "pin")
        val saved = mutableListOf<VaultDelivery>()
        val result = job.write("K", "env", SecretValue("example"), 1uL, { saved += it }) { request ->
            assertNull(request.items.single().expectedGeneration)
            VaultDeliverResponse(listOf(VaultDeliverReceipt("K", VaultDeliverStatus.WRITTEN, generation = 7)))
        }
        assertEquals(VaultResult.WRITTEN, result)
        assertEquals(previous, saved.single())
    }
}
