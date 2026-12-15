package org.sheprd.remote.data

import org.sheprd.model.AddressAttempts
import org.sheprd.model.Computer
import org.sheprd.model.LinkAttempts
import org.sheprd.model.dialRace
import org.sheprd.remote.net.DeviceKey
import org.sheprd.remote.net.RelayManager
import org.sheprd.remote.net.RemoteClient
import org.sheprd.remote.net.UnauthorizedDeviceException

/**
 * Opens a session on [computer], racing the address that last worked (direct or
 * relay), its saved addresses, and its relay proxies with a short stagger so an
 * unreachable LAN IP never stalls off-LAN reconnects. A revoked device stops the race.
 */
internal suspend fun dialSession(
    computer: Computer,
    activeOrigin: String?,
    relays: RelayManager,
    attempts: LinkAttempts,
    traffic: org.sheprd.remote.net.TransferLog,
): Pair<RemoteClient, String> {
    val key = DeviceKey.load(computer)
    val relayed = relays.proxyOrigins(computer)
    val relaySet = relayed.toSet()
    val candidates = computer.sessionOrigins(activeOrigin, fallback = relayed).map { origin ->
        (if (origin in relaySet) AddressAttempts.RELAY else origin) to origin
    }
    return dialRace(
        candidates = candidates,
        update = { attempts.update(computer.device, it) },
        isFinal = { it is UnauthorizedDeviceException },
    ) { origin ->
        val client = RemoteClient(origin, computer.fingerprint, traffic)
        client to client.startSession(computer.device, key).token
    }
}
