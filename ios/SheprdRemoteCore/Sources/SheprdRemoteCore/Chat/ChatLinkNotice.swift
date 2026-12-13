import Foundation

/// What a chat says about the link to its computer while it isn't live.
public struct ChatLinkNotice: Equatable, Sendable {
    public enum Kind: Sendable { case connecting, offline, unpaired }
    public let kind: Kind
    public let title: String
    public let detail: String?

    /// The notice for a chat on `computer` whose link is `status`, or `nil`
    /// while there is nothing to say. Connecting is only mentioned once it
    /// has lasted past the grace period (`patient`).
    public init?(_ status: LinkStatus?, computer: String, patient: Bool) {
        switch status {
        case .offline(let reason):
            let reason = reason.trimmingCharacters(in: .whitespacesAndNewlines)
            self.init(.offline, "Can't reach \(computer)",
                      reason.isEmpty ? "Chat messages can wait on this phone. Retrying…" : reason)
        case .relayBanned:
            self.init(.offline, "Can't reach \(computer)", "The relay banned this network address.")
        case .connecting:
            guard patient else { return nil }
            self.init(.connecting, "Connecting to \(computer)…", nil)
        case .revoked:
            self.init(.unpaired, "\(computer) unpaired this phone", "Pair again to send prompts.")
        case .online, .outdated, nil:
            return nil
        }
    }

    private init(_ kind: Kind, _ title: String, _ detail: String?) {
        self.kind = kind
        self.title = title
        self.detail = detail
    }
}
