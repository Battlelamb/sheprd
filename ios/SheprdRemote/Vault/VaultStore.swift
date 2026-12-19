import CryptoKit
import Foundation
import UIKit
import SheprdRemoteCore

/// The vault as Settings > Vault shows it: the records' metadata, read
/// without a prompt, and the actions that need the vault key, each behind
/// exactly one biometric prompt. Values are opened only for the action that
/// needs them and never kept here.
/// One store for the app: every Vault window on iPad shows and changes
/// this one, so their changes run in order against the same list and none
/// writes an older copy of the file over another's.
@MainActor
@Observable
final class VaultStore {
    static let shared = VaultStore()

    enum Phase: Equatable {
        case loading
        case ready
        /// The file or its key cannot be read; only Reset helps.
        case unreadable(String)
        /// The vault key no longer opens, after a biometric enrollment
        /// change: the values are lost, and these are the names they had.
        case invalidated([String])
    }

    private(set) var phase = Phase.loading
    private(set) var vault = VaultFile()
    private(set) var biometry = VaultKeys.Biometry.available
    /// The last change started. Each change waits for it, so changes run
    /// one at a time from reading `vault` to writing the file: two deletes
    /// confirmed together cannot each write a list the other still holds.
    private var lastChange: Task<Void, Never>?

    private init() {}

    var entries: [VaultEntry] {
        vault.entries.sorted { $0.name.localizedStandardCompare($1.name) == .orderedAscending }
    }

    /// Reads the file, in order with changes, so a read that started
    /// before a save never replaces what the save wrote.
    func load() async {
        try? await serialized { [self] in await read() }
    }

    private func read() async {
        refreshBiometry()
        let result = await Task.detached(priority: .userInitiated) { () -> Result<(VaultFile, Bool), Error> in
            Result { (try VaultDisk.load(), try VaultKeys.hasVaultKey()) }
        }.value
        switch result {
        case let .success((vault, hasKey)):
            self.vault = vault
            // Values without the key that sealed them: the enrollment
            // changed and the Keychain dropped the key.
            phase = !hasKey && !vault.entries.isEmpty ? .invalidated(vault.entries.map(\.name)) : .ready
        case let .failure(error):
            phase = .unreadable(error.localizedDescription)
        }
    }

    func refreshBiometry() {
        biometry = VaultKeys.biometry()
    }

    /// Adds (`id` nil) or changes a record. Checks everything first, so a
    /// refused edit says why before any prompt; asks for the biometric only
    /// when a value is sealed (a new value, or a rename).
    func save(_ id: String?, draft: VaultDraft, value: VaultSecret?) async throws {
        try await serialized { [self] in try await apply(id, draft: draft, value: value) }
    }

    private func apply(_ id: String?, draft: VaultDraft, value: VaultSecret?) async throws {
        try vault.check(id, draft: draft, value: value)
        var key: SymmetricKey?
        if vault.needsKey(id, draft: draft, newValue: value != nil) {
            let reason = id == nil
                ? String(localized: "Add \(draft.normalized().name) to the vault")
                : String(localized: "Save \(draft.normalized().name)")
            key = try await unlock(reason: reason, create: vault.entries.isEmpty)
        }
        // Read again after the prompt: the vault is the one on screen now.
        var next = vault
        if let id {
            try next.update(id, to: draft, value: value, key: key)
        } else if let value, let key {
            try next.add(draft, value: value, key: key)
        }
        try await write(next)
    }

    func delete(_ id: String) async throws {
        try await serialized { [self] in
            var next = vault
            try next.remove(id)
            try await write(next)
        }
    }

    /// Opens one value for showing; the caller hides it again.
    func reveal(_ id: String) async throws -> VaultSecret {
        guard let entry = vault.entry(id) else { throw VaultError.notFound }
        let key = try await unlock(reason: String(localized: "Show \(entry.name)"), create: false)
        return try vault.value(id, key: key)
    }

    /// Opens one value to send it to `computer`, with one biometric prompt.
    /// The value goes only to the caller's memory, for that delivery; it is
    /// never written, logged, or kept here.
    func openForDelivery(_ id: String, to computer: String) async throws -> VaultSecret {
        guard let entry = vault.entry(id), entry.canSend else { throw VaultError.notFound }
        let key = try await unlock(reason: String(localized: "Send \(entry.name) to \(computer)"), create: false)
        guard vault.entry(id) == entry else { throw VaultError.notFound }
        return try vault.value(id, key: key)
    }

    func runBatch(_ jobs: [VaultDestination], via fleet: Fleet, reason: String,
                  report: @escaping @MainActor (Int, VaultResult) -> Void) async throws {
        try await serialized { [self] in
            guard phase == .ready, !jobs.isEmpty, UIApplication.shared.applicationState == .active else {
                throw CancellationError()
            }
            let key = try await unlock(reason: reason, create: false)
            // Face ID itself can briefly take the scene inactive.
            for _ in 0..<10 {
                if UIApplication.shared.applicationState != .inactive { break }
                try await Task.sleep(for: .milliseconds(100))
            }
            for (index, job) in jobs.enumerated() {
                guard UIApplication.shared.applicationState == .active else { throw CancellationError() }
                report(index, .sending)
                do {
                    let result = try await deliver(job, via: fleet, key: key)
                    report(index, result)
                } catch {
                    report(index, .failed)
                }
            }
        }
    }

    /// Called inside the serialized batch. Persist each confirmed receipt
    /// before advancing, so a later refusal cannot lose an earlier write.
    func recordDelivery(_ record: VaultDelivery) async throws {
        var next = vault
        guard let index = next.entries.firstIndex(where: { $0.id == record.entryID }) else {
            throw VaultError.notFound
        }
        try next.entries[index].record(record)
        try await write(next)
    }

    /// Deletes the vault file and its key, after an enrollment change or a
    /// file that cannot be read.
    func reset() async throws {
        try await serialized { [self] in
            try await Task.detached(priority: .userInitiated) { try VaultDisk.erase() }.value
            vault = VaultFile()
            phase = .ready
        }
    }

    /// Runs `change` after every change started before it.
    private func serialized(_ change: @escaping @MainActor () async throws -> Void) async throws {
        let previous = lastChange
        let task = Task { @MainActor in
            await previous?.value
            try await change()
        }
        lastChange = Task { @MainActor in _ = await task.result }
        try await task.value
    }

    private func unlock(reason: String, create: Bool) async throws -> SymmetricKey {
        VaultShield.shared.prompting = true
        defer { VaultShield.shared.prompting = false }
        do {
            return try await VaultKeys.vaultKey(reason: reason, create: create)
        } catch VaultKeys.Failure.invalidated {
            phase = .invalidated(vault.entries.map(\.name))
            throw VaultKeys.Failure.invalidated
        } catch let failure as VaultKeys.Failure where failure == .notEnrolled || failure == .passcodeNotSet {
            refreshBiometry()
            throw failure
        }
    }

    private func write(_ next: VaultFile) async throws {
        try await Task.detached(priority: .userInitiated) { try VaultDisk.save(next) }.value
        vault = next
    }
}
