import Foundation
import SheprdRemoteCore

/// The hosted revision is distinct from a local worktree diff. Only an exact
/// target/viewer match may reuse a confirmation or pending comments.
public struct HostedReview: Equatable, Sendable, Codable {
    public let target: PullRequestTarget
    public let viewerID, login, permission: String
    public let id, head, base, title, body, state: String
    public let baseOid, branch, headRepository: String
    public let fork, draft, own, canEdit, canClose, canReopen, pending, locked: Bool
    public let reviewers: [String]
    public let files: [String: String]
    public let threads: [Thread]
    public let checks: [Check]
    public let incomplete: Bool

    public var writer: Bool { ["ADMIN", "MAINTAIN", "WRITE"].contains(permission) }
    public var open: Bool { state == "OPEN" }
    public var destination: String { "\(target.host.name)/\(target.owner)/\(target.repo) #\(target.number)" }

    public struct Thread: Equatable, Sendable, Codable, Identifiable {
        public let id, path: String
        public let line: Int?
        public let outdated, resolved, canReply, canToggle: Bool
        public let comments: [Comment]
        public let total: Int
    }

    public struct Comment: Equatable, Sendable, Codable, Identifiable {
        public let id, author, body: String
        public let pending: Bool
    }

    public struct Check: Equatable, Sendable, Codable {
        public let name, result: String
        public let url: URL?
        public let run, job: UInt64?
        public var failed: Bool { PullRequestAnswer.Check.state(result) == .failed }
    }

    public struct Inline: Hashable, Sendable, Codable {
        public let path, side, body: String
        public let line: Int
        public init(path: String, line: Int, side: String, body: String) {
            self.path = path
            self.line = line
            self.side = side
            self.body = body
        }
    }

    public enum Verdict: String, CaseIterable, Sendable {
        case comment = "COMMENT"
        case approve = "APPROVE"
        case changes = "REQUEST_CHANGES"
        public var title: String {
            switch self {
            case .comment: "Comment"
            case .approve: "Approve"
            case .changes: "Request changes"
            }
        }
    }

    public enum Action: Sendable, Equatable {
        case review(Verdict, String, [Inline])
        case reply(String, String)
        case resolve(String, Bool)
        case viewed(String, Bool)
        case rerun(UInt64)
        case edit(String, String)
        case reviewer(String, remove: Bool)
        case setDraft(Bool)
        case close(Bool)
    }

    public func sameAccountAndPull(_ other: Self) -> Bool {
        target == other.target && id == other.id && viewerID == other.viewerID && login == other.login
    }

    /// Re-evaluate the specific action against fresh data, ignoring unrelated
    /// updates such as an independent check completing.
    public func permits(_ action: Action, confirmed: Self) -> Bool {
        guard matchesRevision(confirmed),
              state == confirmed.state, draft == confirmed.draft, permission == confirmed.permission,
              !head.isEmpty, state != "MERGED" else { return false }
        switch action {
        case let .review(verdict, body, comments):
            return open && !pending && (!locked || writer) && (!own || verdict == .comment)
                && (verdict == .approve || !body.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty)
                && comments.count <= 50 && comments.allSatisfy {
                    files[$0.path] != nil && ["LEFT", "RIGHT"].contains($0.side) && $0.line > 0 && !$0.body.isEmpty
                }
        case let .reply(key, body):
            return !pending && !body.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty && threads.contains { $0.id == key && $0.canReply }
        case let .resolve(key, value):
            return threads.contains { $0.id == key && $0.canToggle && $0.resolved != value &&
                confirmed.threads.contains($0) }
        case let .viewed(path, value):
            return files[path] != nil && (files[path] == "VIEWED") != value
        case let .rerun(run):
            return open && writer && checks.contains { $0.failed && $0.run == run }
        case let .edit(newTitle, _):
            return canEdit && title == confirmed.title && body == confirmed.body
                && !newTitle.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
        case let .reviewer(name, remove):
            return open && (writer || own) && reviewers.contains(name) == remove
                && name.range(of: #"^/?[A-Za-z0-9][A-Za-z0-9_-]{0,99}$"#, options: .regularExpression) != nil
        case let .setDraft(value): return open && (writer || own) && draft != value
        case let .close(close): return close ? open && canClose : state == "CLOSED" && canReopen
        }
    }
}

extension HostedReview {
    static let query = """
    query Review($owner:String!, $repo:String!, $number:Int!) {
      viewer { id login }
      repository(owner:$owner, name:$repo) {
        nameWithOwner viewerPermission mergeCommitAllowed squashMergeAllowed rebaseMergeAllowed viewerDefaultMergeMethod
        pullRequest(number:$number) {
          id number title body state headRefOid baseRefOid headRepository { nameWithOwner } baseRefName headRefName isCrossRepository isDraft
          viewerDidAuthor viewerCanUpdate viewerCanClose viewerCanReopen locked
          mergeable mergeStateStatus isInMergeQueue
          pending: reviews(first:1, states:[PENDING]) { totalCount }
          reviewRequests(first:50) {
            nodes { requestedReviewer { ... on User { login } ... on Team { slug } } }
          }
          files(first:100) { totalCount nodes { path viewerViewedState } }
          reviewThreads(first:40) {
            totalCount nodes {
              id path line originalLine isResolved isOutdated viewerCanReply viewerCanResolve viewerCanUnresolve
              comments(first:20) {
                totalCount nodes { id body state author { login } }
              }
            }
          }
          commits(last:1) { nodes { commit { statusCheckRollup {
            contexts(first:80) { totalCount nodes {
              ... on CheckRun { name status conclusion detailsUrl checkSuite { app { slug } } }
              ... on StatusContext { context state targetUrl }
            } }
          } } } }
        }
      }
    }
    """

    private static func cleanBody(_ text: String) -> String {
        String(String.UnicodeScalarView(text.unicodeScalars.filter { scalar in
            scalar == "\n" || scalar == "\r" || scalar == "\t" ||
                (scalar.properties.generalCategory != .control && !(0x202A...0x202E).contains(scalar.value)
                 && !(0x2066...0x2069).contains(scalar.value))
        }))
    }

    private typealias Object = [String: Any]

    init(data: Data, target: PullRequestTarget) throws {
        guard let root = try JSONSerialization.jsonObject(with: data) as? Object, root["errors"] == nil,
              let result = root["data"] as? Object, let viewer = result["viewer"] as? Object,
              let login = viewer["login"] as? String, !login.isEmpty,
              let viewerID = viewer["id"] as? String, !viewerID.isEmpty,
              let repo = result["repository"] as? Object, let pr = repo["pullRequest"] as? Object,
              (repo["nameWithOwner"] as? String)?.lowercased() == "\(target.owner)/\(target.repo)".lowercased(),
              let baseOid = pr["baseRefOid"] as? String, !baseOid.isEmpty,
              let branch = pr["headRefName"] as? String, !branch.isEmpty,
              let id = pr["id"] as? String, !id.isEmpty, pr["number"] as? UInt64 == target.number,
              let head = pr["headRefOid"] as? String, !head.isEmpty,
              let base = pr["baseRefName"] as? String, let state = pr["state"] as? String,
              let title = pr["title"] as? String, let body = pr["body"] as? String,
              let own = pr["viewerDidAuthor"] as? Bool, let draft = pr["isDraft"] as? Bool
        else { throw GitHubError.malformed }
        self.target = target
        self.login = login
        self.viewerID = viewerID
        self.id = id
        self.baseOid = baseOid
        self.branch = branch
        headRepository = (pr["headRepository"] as? Object)?["nameWithOwner"] as? String ?? ""
        self.head = head
        self.base = base
        self.state = state
        self.title = PullRequestAnswer.clean(title)
        self.body = Self.cleanBody(body)
        self.own = own
        self.draft = draft
        permission = repo["viewerPermission"] as? String ?? "Unknown"
        fork = pr["isCrossRepository"] as? Bool == true
        locked = pr["locked"] as? Bool != false
        canEdit = pr["viewerCanUpdate"] as? Bool == true && self.title == title && self.body == body
        canClose = pr["viewerCanClose"] as? Bool == true
        canReopen = pr["viewerCanReopen"] as? Bool == true
        pending = (pr["pending"] as? Object)?["totalCount"] as? Int != 0
        var partial = false
        func nodes(_ obj: Object, _ key: String) -> [Object] {
            let group = obj[key] as? Object
            let values = (group?["nodes"] as? [Any])?.compactMap { $0 as? Object } ?? []
            if (group?["totalCount"] as? Int ?? 0) > values.count { partial = true }
            return values
        }
        reviewers = nodes(pr, "reviewRequests").compactMap {
            let requested = $0["requestedReviewer"] as? Object
            return requested?["login"] as? String ?? (requested?["slug"] as? String).map { "/" + $0 }
        }
        var states = [String: String]()
        for file in nodes(pr, "files") {
            guard let path = file["path"] as? String, PullRequestAnswer.clean(path) == path else { continue }
            states[path] = file["viewerViewedState"] as? String
        }
        files = states
        threads = nodes(pr, "reviewThreads").compactMap { row in
            guard let id = row["id"] as? String, let path = row["path"] as? String,
                  let resolved = row["isResolved"] as? Bool else { return nil }
            let comments = nodes(row, "comments").compactMap { item -> Comment? in
                guard let key = item["id"] as? String, let text = item["body"] as? String else { return nil }
                let author = (item["author"] as? Object)?["login"] as? String ?? "ghost"
                return Comment(id: key, author: PullRequestAnswer.clean(author), body: Self.cleanBody(text),
                               pending: item["state"] as? String == "PENDING")
            }
            let total = (row["comments"] as? Object)?["totalCount"] as? Int ?? comments.count
            return Thread(id: id, path: PullRequestAnswer.clean(path), line: (row["line"] as? Int) ?? row["originalLine"] as? Int,
                          outdated: row["isOutdated"] as? Bool == true, resolved: resolved,
                          canReply: row["viewerCanReply"] as? Bool == true,
                          canToggle: total == comments.count && row[resolved ? "viewerCanUnresolve" : "viewerCanResolve"] as? Bool == true,
                          comments: comments, total: total)
        }
        let commit = nodes(pr, "commits").first?["commit"] as? Object
        let rollup = commit?["statusCheckRollup"] as? Object ?? [:]
        checks = nodes(rollup, "contexts").map { row in
            let name = (row["name"] ?? row["context"]) as? String ?? "Check"
            let result = (row["conclusion"] as? String) ?? (row["status"] as? String) ?? (row["state"] as? String) ?? "Unknown"
            let raw = (row["detailsUrl"] ?? row["targetUrl"]) as? String ?? ""
            let url = PullRequestAnswer.linkable(raw) ? URL(string: raw) : nil
            let app = (row["checkSuite"] as? Object)?["app"] as? Object
            let prefix = "\(target.host.web)/\(target.owner)/\(target.repo)/actions/runs/"
            let parts = raw.prefix(prefix.count).lowercased() == prefix.lowercased() && app?["slug"] as? String == "github-actions"
                ? raw.dropFirst(prefix.count).prefix { $0 != "?" && $0 != "#" }.split(separator: "/") : []
            return Check(name: PullRequestAnswer.clean(name), result: result, url: url,
                         run: parts.first.flatMap { UInt64($0) },
                         job: parts.count == 3 && parts[1] == "job" ? UInt64(parts[2]) : nil)
        }
        incomplete = partial
    }
}

extension PullRequestTarget {
    /// Older hosts may send just the badge URL. Reject a mismatch instead
    /// of targeting a different repository with the same pull number.
    public static func badge(_ workspace: Home.Workspace) -> Self? {
        guard let badge = workspace.pullRequest, badge.number > 0,
              let url = URLComponents(string: badge.url), url.scheme == "https", let name = url.host,
              url.user == nil, url.password == nil, url.query == nil, url.fragment == nil,
              let host = GitHubHost(name + (url.port.map { ":\($0)" } ?? "")) else { return nil }
        let parts = url.percentEncodedPath.split(separator: "/").map(String.init)
        guard parts.count == 4, parts[2] == "pull", parts[3] == String(badge.number),
              parts.prefix(2).allSatisfy({ $0 != "." && $0 != ".." &&
                  $0.range(of: #"^[a-zA-Z0-9_.-]{1,128}$"#, options: .regularExpression) != nil
              }) else { return nil }
        if let repo = workspace.github {
            guard GitHubHost(repo.host) == host, repo.owner.lowercased() == parts[0].lowercased(),
                  repo.repo.lowercased() == parts[1].lowercased() else { return nil }
        }
        return Self(host: host, owner: parts[0], repo: parts[1], number: badge.number)
    }
}
