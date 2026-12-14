import Foundation

public enum GitAction: String, Codable, Sendable {
    case status, diff, history, detail, preview, receipt
    case stage, unstage, discard, commit, fetch, fastForward, push, publish, create

    public var writes: Bool {
        switch self {
        case .status, .diff, .history, .detail, .preview, .receipt: false
        default: true
        }
    }
}

public struct GitRequest: Encodable, Sendable {
    public var action: GitAction
    public var snapshot: String
    public var id = ""
    public var paths: [String] = []
    public var staged = false
    public var offset = 0
    public var revision = ""
    public var message = ""
    public var title = ""
    public var draft = true
    public var base = ""
    public var head = ""
    public var purpose: GitAction?
    public var `guard` = ""

    public init(_ action: GitAction, snapshot: String = "") {
        self.action = action
        self.snapshot = snapshot
        if action.writes { id = UUID().uuidString }
    }
}

public struct GitStatus: Decodable, Sendable {
    public let version: Int
    public let snapshot, branch, worktree, head, author, upstream, tip, remote, destination: String
    public let ahead, behind: Int
    public let blocked, github: Bool
    public let files: [GitEntry]

    public var staged: [GitEntry] { files.filter { !$0.conflict && !$0.staged.isEmpty } }
    public var unstaged: [GitEntry] { files.filter { !$0.conflict && !$0.unstaged.isEmpty } }
    public var canAdvance: Bool { !blocked && files.isEmpty && behind > 0 && ahead == 0 && !tip.isEmpty }
    public var canPush: Bool { !blocked && github && !tip.isEmpty && ahead > 0 && behind == 0 }

    /// Interactive review may offer this only for a matching live worktree diff.
    public func reviewAction(path: String, staged: Bool, snapshot: String) -> GitRequest? {
        guard !blocked, version == 1, snapshot == self.snapshot,
              (staged ? self.staged : unstaged).contains(where: { $0.path == path }) else { return nil }
        var request = GitRequest(staged ? .unstage : .stage, snapshot: snapshot)
        request.paths = [path]
        return request
    }
}

public struct GitEntry: Decodable, Sendable, Hashable {
    public let path, staged, unstaged: String
    public let conflict: Bool
}

public struct GitHistoryItem: Decodable, Sendable, Identifiable, Hashable {
    public let id, subject, author, date: String
}

public struct GitPreview: Decodable, Sendable {
    public let `guard`, account, baseRepository, headRepository, baseRef, headRef, baseOid, headOid: String
}

public struct GitReply: Decodable, Sendable {
    public let message: String
    public let status: GitStatus?
    public let preview: GitPreview?
    public let history: [GitHistoryItem]
    public let pull: GitPullHandoff?
    public let failed, unknown: Bool
}
