package org.sheprd.remote.vault

import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext
import org.sheprd.remote.net.RemoteClient
import org.sheprd.vault.LeaseRequest
import org.sheprd.vault.SyncAck
import org.sheprd.vault.SyncPullQuery
import org.sheprd.vault.SyncPush
import org.sheprd.vault.VaultSyncWire

suspend fun RemoteClient.vaultSync(body: SyncPush, bearer: String) = withContext(Dispatchers.IO) {
    VaultSyncWire.pushReply(vaultPost("sync", VaultSyncWire.encode(body), bearer))
}

suspend fun RemoteClient.vaultSyncPull(body: SyncPullQuery, bearer: String) = withContext(Dispatchers.IO) {
    VaultSyncWire.pullReply(vaultPost("sync/pull", VaultSyncWire.encode(body), bearer)).also { reply ->
        require(reply.envelopes.all { it.recipientMemberId.equals(body.recipient, ignoreCase = true) })
    }
}

suspend fun RemoteClient.vaultSyncAck(body: SyncAck, bearer: String) = withContext(Dispatchers.IO) {
    VaultSyncWire.ackReply(vaultPost("sync/ack", VaultSyncWire.encode(body), bearer))
}

suspend fun RemoteClient.vaultLease(body: LeaseRequest, bearer: String) = withContext(Dispatchers.IO) {
    VaultSyncWire.grant(vaultPost("lease", VaultSyncWire.encode(body), bearer))
}
