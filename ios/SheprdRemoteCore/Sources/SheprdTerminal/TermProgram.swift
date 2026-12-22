import SheprdRemoteCore

/// What a computer's home says runs in one pane, compared across a lost
/// link: input typed for one program must not reach whatever follows it.
public struct TermProgram: Equatable, Sendable {
    public enum Agent: Equatable, Sendable {
        /// The home cannot tell: it names one agent for a whole tab.
        case unknown
        case none
        case named(String?)
    }

    /// Whether the home lists the pane.
    public var listed: Bool
    public var agent: Agent
    public var job: Home.TerminalRow.Job?

    public init(pane: String, in terminals: [Home.TerminalRow]) {
        guard let row = terminals.first(where: { $0.panes.contains { $0.pane == pane } }) else {
            listed = false
            agent = .unknown
            return
        }
        listed = true
        job = row.panes.first { $0.pane == pane }?.job
        if let found = row.agent {
            let here = found.pane.map { $0 == pane } ?? (row.panes.count == 1)
            agent = here ? .named(found.name) : row.panes.count == 1 ? .none : .unknown
        } else {
            agent = .none
        }
    }

    /// Whether what ran here is known to be gone in `later`: the pane
    /// closed, its agent left or was replaced, or its command ended. What a
    /// computer does not say never counts, and neither does a program
    /// started from a shell that was waiting.
    public func ended(in later: TermProgram) -> Bool {
        guard listed else { return false }
        guard later.listed else { return true }
        if case let .named(before) = agent {
            switch later.agent {
            case .none: return true
            case let .named(now) where now != before: return true
            case .named, .unknown: break
            }
        }
        if case .running = job, let now = later.job, now != .other, now != job { return true }
        return false
    }
}
