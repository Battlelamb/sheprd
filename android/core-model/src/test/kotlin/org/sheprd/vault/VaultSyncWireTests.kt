package org.sheprd.vault

import java.io.File
import kotlinx.serialization.encodeToString
import kotlinx.serialization.json.Json
import kotlinx.serialization.json.jsonObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertThrows
import org.junit.Assert.assertTrue
import org.junit.Test

class VaultSyncWireTests {
    private val json = Json { encodeDefaults = true }

    private inline fun <reified T> roundTrip(name: String): T {
        val path = "ios/SheprdRemoteCore/Tests/SheprdRemoteCoreTests/Fixtures/vault/sync-v1.json"
        val fixture = listOf(File("../../$path"), File("../$path"), File(path)).first { it.exists() }
        val example = Json.parseToJsonElement(fixture.readText()).jsonObject.getValue(name)
        val decoded = json.decodeFromString<T>(example.toString())
        assertEquals(example, Json.parseToJsonElement(json.encodeToString(decoded)))
        return decoded
    }

    @Test
    fun rustWireVectors() {
        val push = roundTrip<SyncPush>("sync_push")
        assertEquals(SyncKind.entries.toList(), push.envelopes.map { it.kind })
        roundTrip<SyncPushReply>("sync_push_reply")
        roundTrip<SyncPullQuery>("sync_pull_query")
        roundTrip<SyncPullReply>("sync_pull_reply")
        roundTrip<SyncAck>("sync_ack")
        roundTrip<SyncAckReply>("sync_ack_reply")
        roundTrip<LeaseRequest>("lease_request")
        val grant = roundTrip<LeaseGrant>("lease_grant")
        assertFalse(grant.toString().contains(grant.accessToken))
    }

    @Test
    fun limitsAndDefaults() {
        val sender = "a".repeat(64)
        val recipient = "b".repeat(64)
        val item = SyncEnvelope("e_1", sender, recipient, ULong.MAX_VALUE, 0uL, SyncKind.ENTRY, "AQ==")
        VaultSyncWire.encode(SyncPush(List(64) { item }))
        assertThrows(IllegalArgumentException::class.java) { SyncPush(List(65) { item }) }
        assertThrows(IllegalArgumentException::class.java) { item.copy(seq = 0uL) }
        assertThrows(IllegalArgumentException::class.java) { item.copy(recipientMemberId = sender.uppercase()) }
        assertThrows(IllegalArgumentException::class.java) { item.copy(ciphertextB64 = "AR==") }
        assertThrows(IllegalArgumentException::class.java) { LeaseRequest("../x") }
        assertThrows(IllegalArgumentException::class.java) { LeaseRequest("key", "invalid") }
        assertThrows(IllegalArgumentException::class.java) { LeaseGrant("é".repeat(8193), 1uL, sender) }
        assertFalse(VaultSyncWire.pullReply("""{"envelopes":[],"resync_required":false}""").more)
    }

    @Test
    fun deliveryGenerationsArePerComputer() {
        val first = VaultDelivery("e", "vm", VaultDelivery.Target(), "env", 1, VaultDelivery.State.WRITTEN, 1uL)
        val entry = VaultEntry("e", "TOKEN", created = 1, updated = 2, sealed = "opaque")
            .record(first).record(first.copy(computer = "other"))
        val next = first.copy(generation = 2)
        val rotated = entry.record(next)
        assertThrows(IllegalArgumentException::class.java) { rotated.record(first) }
        val removed = rotated.record(next.copy(state = VaultDelivery.State.REMOVED))
        assertThrows(IllegalArgumentException::class.java) { removed.record(next) }
        assertEquals(listOf(VaultDelivery.State.REMOVED, VaultDelivery.State.WRITTEN), removed.deliveries.map { it.state })
    }

    @Test
    fun legacyEntriesAndComputerScope() {
        val file = VaultCodec.decode("""{"version":1,"entries":[{"id":"e","name":"TOKEN","created":1,"updated":2,"sealed":"opaque"}]}""")
        val old = file.entries.single()
        assertEquals(SyncMode.Replicate, old.sync)
        assertEquals(CredentialOrigin.User, old.origin)
        assertTrue(old.deliveries.isEmpty())
        assertFalse(old.deployable)
        val entry = old.copy(scope = VaultScope(anyComputer = true))
        assertTrue(entry.deployable)
        assertFalse(entry.copy(scope = entry.scope.copy(repositories = listOf("org/app"))).deployable)
        assertFalse(entry.copy(sync = SyncMode.LocalOnly).deployable)
        val lease = entry.copy(
            sync = SyncMode.BrokeredLease("studio"),
            origin = CredentialOrigin.Sheprd("cloud", "demo"),
            deliveries = listOf(VaultDelivery("e", "vm", VaultDelivery.Target(), "env", 4, VaultDelivery.State.WRITTEN, 1uL)),
        )
        assertFalse(lease.deployable)
        val encoded = VaultCodec.encode(VaultFile(entries = listOf(lease)))
        assertTrue(encoded.contains(""""kind":"brokered_lease""""))
        assertTrue(encoded.contains(""""refresh_owner":"studio""""))
        assertEquals(lease, VaultCodec.decode(encoded).entries.single())
    }
}
