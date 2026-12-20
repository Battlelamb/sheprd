import Foundation

/// Which vault entries a pending request may be offered
/// (`docs/mobile-secret-vault-plan.md`, Scoping): scope limits what the
/// phone offers and sends, so an entry outside it is sent only when the
/// person picks it.
public enum VaultMatch {
    /// Why an entry is not offered for a request.
    public enum Miss: Equatable, Hashable, Sendable {
        /// The entry is named otherwise than the requested key.
        case name
        /// Its scope names neither any computer nor this one.
        case computer
        /// It lists repositories, and the request's is not one of them.
        case repository
    }

    /// Everything that keeps `entry` from matching `request`, which the
    /// phone fetched from the paired computer `device`; empty when it
    /// matches. The request's computer name is the daemon's word for
    /// itself, so the device id of the computer asked stands for it.
    public static func misses(_ entry: VaultEntry, for request: VaultRequest, device: String) -> [Miss] {
        var misses: [Miss] = []
        if entry.name != request.key { misses.append(.name) }
        let scope = entry.scope.normalized()
        if !scope.anyComputer, !scope.computers.contains(device) { misses.append(.computer) }
        if !scope.repositories.isEmpty {
            let repository = request.repository?.trimmingCharacters(in: .whitespacesAndNewlines)
            if !scope.repositories.contains(where: { $0 == repository }) { misses.append(.repository) }
        }
        return misses
    }

    public static func matches(_ entry: VaultEntry, for request: VaultRequest, device: String) -> Bool {
        entry.canSend && misses(entry, for: request, device: device).isEmpty
    }

    /// The entry to offer for `request`: names are unique in a vault, so
    /// there is at most one.
    public static func entry(in entries: [VaultEntry], for request: VaultRequest, device: String) -> VaultEntry? {
        entries.first { matches($0, for: request, device: device) }
    }
}

extension VaultMatch.Miss {
    /// Why the entry is not offered, for the "Choose from vault" list.
    public func words(key: String) -> String {
        switch self {
        case .name: "Named otherwise than \(key)"
        case .computer: "Not scoped to this computer"
        case .repository: "Scoped to other repositories"
        }
    }
}
