import Foundation
import SheprdRemoteCore

@MainActor
@Observable
final class DeploySecrets {
    private static let last = "vault.deploy.last"
    private static let pending = "vault.deploy.pending"
    var selected = Set(UserDefaults.standard.stringArray(forKey: DeploySecrets.last) ?? [])
    private(set) var ids: [String] = []
    private(set) var device = ""
    private(set) var pin = ""
    private(set) var results: [String: VaultResult] = [:]
    private(set) var busy = false
    private(set) var automatic = true
    private var remaining: [String] { ids.filter { results[$0] != .written } }
    var hasPending: Bool { !remaining.isEmpty || busy }

    init() {
        let saved = UserDefaults.standard.stringArray(forKey: Self.pending) ?? []
        if saved.count >= 3 {
            device = saved[0]
            pin = saved[1]
            ids = Array(saved.dropFirst(2))
        }
    }

    func snapshot(from store: VaultStore) -> [String] {
        let ids = store.phase == .ready ? store.entries.filter { $0.deployable && selected.contains($0.id) }.map(\.id) : []
        UserDefaults.standard.set(ids, forKey: Self.last)
        return ids
    }

    func connected(_ computer: Computer, ids: [String]) {
        device = computer.device
        pin = computer.fingerprint.hex
        self.ids = ids
        results = [:]
        automatic = true
        persist()
    }

    private func persist() {
        if remaining.isEmpty { UserDefaults.standard.removeObject(forKey: Self.pending) }
        else { UserDefaults.standard.set([device, pin] + remaining, forKey: Self.pending) }
    }

    func clear() {
        guard !busy else { return }
        ids = []
        results = [:]
        persist()
    }

    func start(_ app: AppModel) {
        guard !busy, hasPending else { return }
        automatic = false
        busy = true
        let jobs = remaining.map { VaultDeliveryJob(id: $0, device: device, pin: pin) }
        let name = app.computers.displayName(forDevice: device) ?? device
        Task {
            defer { busy = false }
            do {
                try await app.vault.runBatch(jobs, via: app.fleet, reason: "Send selected secrets to \(name)") { index, result in
                    self.results[jobs[index].id] = result
                    if result == .written { self.persist() }
                }
            } catch {
                // A cancelled prompt leaves every unconfirmed item available for Retry.
                for id in remaining { results[id] = .waiting }
            }
        }
    }
}
