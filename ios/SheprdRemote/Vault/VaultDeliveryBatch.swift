import CryptoKit
import Foundation
import SheprdRemoteCore
import UIKit

/// Batches carry identifiers only. Read the value under the store's change
/// lock after authorizing the whole batch, one request at a time.
struct VaultDeliveryJob: Sendable {
    let id: String
    let device: String
    let pin: String
    var previous: VaultDelivery?
    var remove = false
}

enum VaultResult: Equatable {
    case waiting, sending, written, removed, superseded, skipped, refused, failed

    var title: String {
        switch self {
        case .waiting: "Pending"
        case .sending: "Sending…"
        case .written: "Written"
        case .removed: "Removed"
        case .superseded: "Newer copy kept"
        case .skipped: "Skipped · check scope or pairing"
        case .refused: "Refused"
        case .failed: "Couldn’t confirm delivery"
        }
    }
}

extension VaultStore {
    func deliver(_ job: VaultDeliveryJob, via fleet: Fleet, key: SymmetricKey) async throws -> VaultResult {
        guard let entry = vault.entry(job.id),
              let machine = fleet.machines.first(where: { $0.id == job.device }),
              machine.computer.fingerprint.hex == job.pin,
              Fleet.isOnline(machine.status) else { return .skipped }
        if let previous = job.previous {
            guard previous.entryID == job.id, previous.computer == job.device, previous.target == .computer,
                  previous.generation > 0, previous.state == .written, entry.deliveries.contains(previous)
            else { return .skipped }
        }

        let name = job.previous?.name ?? entry.name
        let dest = job.previous?.dest ?? "env"
        if job.remove, var record = job.previous {
            let item = VaultRemoveItem(name: name, target: .computer, dest: dest, generation: record.generation)
            let receipts = try await fleet.call(job.device) { client, token in
                try await Self.requireForeground(client, pin: job.pin)
                return try await client.vaultRemove(VaultRemoveRequest(items: [item]), bearer: token)
            }
            guard receipts.count == 1, let receipt = receipts.first, receipt.name == name else { return .failed }
            switch receipt.status {
            case .removed, .absent, .superseded:
                record.state = .removed
                record.at = UInt64(Date().timeIntervalSince1970)
                record.receipt = nil
                try await recordDelivery(record)
                return receipt.status == .superseded ? .superseded : .removed
            default: return .failed
            }
        }

        guard !job.remove, entry.allowsComputer(job.device), job.previous != nil || entry.deployable else { return .skipped }
        if let previous = job.previous {
            // Avoid sending a known stale update, even to older daemons.
            // The write itself checks expected_generation to catch races.
            let held = try await fleet.call(job.device) { client, token in
                try await Self.requireForeground(client, pin: job.pin)
                return try await client.vaultHeld(bearer: token)
            }
            guard held.contains(where: {
                $0.name == name && $0.target == .computer && $0.dest == dest && $0.generation == previous.generation
            }) else { return .superseded }
        }
        guard UIApplication.shared.applicationState == .active else { return .waiting }
        return try await job.write(
            name: name, dest: dest, value: vault.value(job.id, key: key), save: recordDelivery
        ) { request in
            try await fleet.call(job.device) { client, token in
                try await Self.requireForeground(client, pin: job.pin)
                return try await client.vaultDeliver(request, bearer: token)
            }
        }
    }

    private static func requireForeground(_ client: RemoteClient, pin: String) throws {
        guard UIApplication.shared.applicationState == .active, client.fingerprint.hex == pin else {
            throw CancellationError()
        }
    }
}

extension VaultDeliveryJob {
    @MainActor
    func write(
        name: String, dest: String, value: VaultSecret,
        save: @MainActor (VaultDelivery) async throws -> Void,
        deliver: @MainActor (VaultDeliverRequest) async throws -> [VaultDeliverReceipt]
    ) async throws -> VaultResult {
        let item = VaultDeliverItem(
            name: name, value: value, target: .computer, dest: dest, expectedGeneration: previous?.generation
        )
        let receipts = try await deliver(VaultDeliverRequest(items: [item]))
        guard receipts.count == 1, let receipt = receipts.first, receipt.name == name else { return .failed }
        if receipt.status == .refused {
            return receipt.reason == .superseded ? .superseded : .refused
        }
        guard receipt.status == .written, let generation = receipt.generation,
              generation > (previous?.generation ?? 0) else { return .failed }
        var next = previous ?? VaultDelivery(entryID: id, computer: device, generation: generation,
                                            name: name, fingerprint: pin)
        next.generation = generation
        next.at = UInt64(Date().timeIntervalSince1970)
        next.receipt = nil
        next.fingerprint = pin
        next.name = name
        try await save(next)
        return .written
    }
}
