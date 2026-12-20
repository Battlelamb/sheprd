import Foundation

/// What the dot on the person's avatar says of their computers, as
/// Android's `AccountLink` does: one that needs a look outweighs one
/// connecting, which outweighs one being connected. A computer that is
/// merely offline, such as one asleep or carried away, needs no look: it
/// grays the dot only when no computer is reachable.
public enum AccountLink: Equatable, Sendable {
    case connected
    case connecting
    /// Every computer is offline.
    case offline
    case attention

    /// One computer's link, as the avatar weighs it.
    public struct Entry: Equatable, Sendable {
        public var status: LinkStatus
        public var needsUpdate: Bool

        public init(status: LinkStatus, needsUpdate: Bool = false) {
            self.status = status
            self.needsUpdate = needsUpdate
        }
    }

    /// Nil with no computer paired: there is nothing to report.
    public init?(_ entries: [Entry]) {
        guard !entries.isEmpty else { return nil }
        let attention = entries.contains { entry in
            if entry.needsUpdate { return true }
            switch entry.status {
            case .online, .connecting, .offline: return false
            case .relayBanned, .revoked, .outdated: return true
            }
        }
        if attention {
            self = .attention
        } else if entries.contains(where: { $0.status == .connecting }) {
            self = .connecting
        } else if entries.contains(where: { if case .online = $0.status { true } else { false } }) {
            self = .connected
        } else {
            self = .offline
        }
    }

    /// Read with the avatar, so the dot never speaks by color alone.
    public var label: String {
        switch self {
        case .connected: "All computers connected"
        case .connecting: "Connecting to a computer"
        case .offline: "Every computer offline"
        case .attention: "A computer needs a look"
        }
    }
}

/// The lines of the account sheet's quick section.
public enum AccountSummary {
    private static func connectionIssue(status: LinkStatus, needsUpdate: Bool) -> String? {
        if needsUpdate { return "Needs an update" }
        switch status {
        case .online: return nil
        case .connecting: return "Connecting"
        case .offline: return "Offline"
        case .relayBanned: return "Relay refused"
        case .revoked: return "Unpaired"
        case .outdated: return "Needs an update"
        }
    }

    /// Only fresh readings belong in New Workspace. The computer can still
    /// report load while its agent daemon is unreachable.
    public enum WorkspaceComputer: Equatable, Sendable {
        case unavailable(String)
        case online(load: Home.Load?, working: Int?)

        public init(status: LinkStatus, stale: Bool, home: Home?) {
            if let issue = connectionIssue(status: status, needsUpdate: !stale && home?.needsUpdate == true) {
                self = .unavailable(issue)
            } else if let home, !stale {
                self = .online(load: home.load, working: home.connected ? home.workingAgents : nil)
            } else {
                self = .unavailable("Updating…")
            }
        }
    }

    /// A computer's line: its agents and load while it is reachable, else
    /// what is wrong with it. "1 waiting · 38% CPU", "Idle", "Offline".
    public static func computerLine(status: LinkStatus, needsUpdate: Bool, home: Home?) -> String {
        if let issue = connectionIssue(status: status, needsUpdate: needsUpdate) { return issue }
        let cpu = home?.load.map { " · \($0.cpu)% CPU" } ?? ""
        let waiting = home?.waiting ?? 0
        let working = home?.working ?? 0
        if waiting > 0 { return "\(waiting) waiting\(cpu)" }
        if working > 0 { return "\(working) working\(cpu)" }
        return "Idle\(cpu)"
    }

    /// An account's tightest plan limit, as the account sheet lists it.
    public struct Limit: Equatable, Identifiable, Sendable {
        /// The account, not only its provider: two computers can be signed
        /// in to different accounts of one provider.
        public let id: String
        public let reading: ProviderReading
        public let window: UsageWindow
    }

    /// Every account with a plan limit, the closest to running out first,
    /// an account signed in on several computers counted once.
    public static func tightest(_ snapshots: [ProviderUsage], at now: Date = .now) -> [Limit] {
        ProviderAccounts.merge(snapshots)
            .compactMap { account -> Limit? in
                guard let window = account.reading.tightestWindow else { return nil }
                let who = account.reading.email.map { "e:\($0.lowercased())" } ?? "c:\(account.computers.first ?? 0)"
                return Limit(id: "\(account.reading.id)/\(who)", reading: account.reading, window: window)
            }
            .sorted { $0.reading.urgency(at: now) > $1.reading.urgency(at: now) }
    }

    /// Where a plan limit stands: "62% used · resets in 2h 18m".
    public static func usageLine(_ window: UsageWindow, at now: Date = .now) -> String {
        guard let left = window.resetsIn(at: now), left > 0 else { return "\(window.percentUsed)% used" }
        return "\(window.percentUsed)% used · resets in \(UsageWindow.countdown(left))"
    }

    /// "2 paired · 2 online".
    public static func pairedLine(paired: Int, online: Int) -> String {
        "\(paired) paired · \(online) online"
    }

    /// What the avatar's exclamation mark is about, counted by reason:
    /// "1 unpaired · 2 need an update". Nil when no computer needs a look;
    /// one merely offline does not.
    public static func troubleLine(_ entries: [AccountLink.Entry]) -> String? {
        var unpaired = 0, refused = 0, update = 0
        for entry in entries {
            if entry.needsUpdate {
                update += 1
                continue
            }
            switch entry.status {
            case .online, .connecting, .offline: break
            case .revoked: unpaired += 1
            case .relayBanned: refused += 1
            case .outdated: update += 1
            }
        }
        let parts = [
            unpaired > 0 ? "\(unpaired) unpaired" : nil,
            refused > 0 ? "\(refused) refused by the relay" : nil,
            update > 0 ? "\(update) \(update == 1 ? "needs" : "need") an update" : nil,
        ].compactMap { $0 }
        return parts.isEmpty ? nil : parts.joined(separator: " · ")
    }
}
