import Foundation
import SheprdRemoteCore

/// Caches per-computer `NewOptions` (projects, installed agents, models,
/// thinking levels, modes), open workspaces (including PR numbers), and last
/// share-sheet picks inside the App Group so the iOS Share Sheet opens
/// instantly before live network refresh completes.
struct ShareOptionsCache: Codable, Sendable {
    struct CachedWorkspace: Codable, Hashable, Sendable, Identifiable {
        var id: String
        var label: String
        var branch: String?
        var cwd: String
        var repoLabel: String?
        var prNumber: UInt64?
        var prTone: Home.PullRequest.Tone?
        var labels: [String]

        init(
            id: String,
            label: String,
            branch: String? = nil,
            cwd: String,
            repoLabel: String? = nil,
            prNumber: UInt64? = nil,
            prTone: Home.PullRequest.Tone? = nil,
            labels: [String] = []
        ) {
            self.id = id
            self.label = label
            self.branch = branch
            self.cwd = cwd
            self.repoLabel = repoLabel
            self.prNumber = prNumber
            self.prTone = prTone
            self.labels = labels
        }

        init(workspace: Home.Workspace) {
            id = workspace.id
            label = workspace.label
            branch = workspace.branch
            cwd = workspace.cwd
            repoLabel = workspace.worktree?.label
            prNumber = workspace.pullRequest?.number
            prTone = workspace.pullRequest?.tone
            labels = workspace.labels ?? []
        }

        func matches(query: String) -> Bool {
            ShareWorktreeSearch.matches(
                query: query,
                label: label,
                branch: branch,
                repoLabel: repoLabel,
                cwd: cwd,
                labels: labels,
                prNumber: prNumber
            )
        }
    }

    struct Picks: Codable, Hashable, Sendable {
        var computerId: String = ""
        var projectPath: String = ""
        var worktreeMode: String = "new"
        var workspaceId: String = ""
        var agentId: String = "claude"
        var modelId: String = ""
        var thoughtId: String = ""
        var modeId: String = ""
        var autoAccept: Bool = false

        init(
            computerId: String = "",
            projectPath: String = "",
            worktreeMode: String = "new",
            workspaceId: String = "",
            agentId: String = "claude",
            modelId: String = "",
            thoughtId: String = "",
            modeId: String = "",
            autoAccept: Bool = false
        ) {
            self.computerId = computerId
            self.projectPath = projectPath
            self.worktreeMode = worktreeMode
            self.workspaceId = workspaceId
            self.agentId = agentId
            self.modelId = modelId
            self.thoughtId = thoughtId
            self.modeId = modeId
            self.autoAccept = autoAccept
        }

        init(from decoder: Decoder) throws {
            let c = try decoder.container(keyedBy: CodingKeys.self)
            computerId = try c.decodeIfPresent(String.self, forKey: .computerId) ?? ""
            projectPath = try c.decodeIfPresent(String.self, forKey: .projectPath) ?? ""
            worktreeMode = try c.decodeIfPresent(String.self, forKey: .worktreeMode) ?? "new"
            workspaceId = try c.decodeIfPresent(String.self, forKey: .workspaceId) ?? ""
            agentId = try c.decodeIfPresent(String.self, forKey: .agentId) ?? "claude"
            modelId = try c.decodeIfPresent(String.self, forKey: .modelId) ?? ""
            thoughtId = try c.decodeIfPresent(String.self, forKey: .thoughtId) ?? ""
            modeId = try c.decodeIfPresent(String.self, forKey: .modeId) ?? ""
            autoAccept = try c.decodeIfPresent(Bool.self, forKey: .autoAccept) ?? false
        }
    }

    /// Keyed by computer CA fingerprint string (`computer.fingerprint.hex`).
    var byComputer: [String: NewOptions] = [:]
    var workspacesByComputer: [String: [CachedWorkspace]] = [:]
    var picks: Picks = Picks()

    init(
        byComputer: [String: NewOptions] = [:],
        workspacesByComputer: [String: [CachedWorkspace]] = [:],
        picks: Picks = Picks()
    ) {
        self.byComputer = byComputer
        self.workspacesByComputer = workspacesByComputer
        self.picks = picks
    }

    init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        byComputer = try c.decodeIfPresent([String: NewOptions].self, forKey: .byComputer) ?? [:]
        workspacesByComputer = try c.decodeIfPresent([String: [CachedWorkspace]].self, forKey: .workspacesByComputer) ?? [:]
        picks = try c.decodeIfPresent(Picks.self, forKey: .picks) ?? Picks()
    }

    #if os(iOS)
    private static let suiteName = "group.so.pen.herdr.remote"

    /// Read at form open, even when the app stayed alive while sharing.
    /// The app's previous private value moves here on its first read.
    static var recentWorkspace: RecentWorkspace.Made? {
        get {
            let key = "recentWorkspace"
            let shared = UserDefaults(suiteName: suiteName) ?? .standard
            if let old = UserDefaults.standard.data(forKey: key), shared !== UserDefaults.standard {
                if shared.data(forKey: key) == nil { shared.set(old, forKey: key) }
                UserDefaults.standard.removeObject(forKey: key)
            }
            return shared.data(forKey: key).flatMap { try? JSONDecoder().decode(RecentWorkspace.Made.self, from: $0) }
        }
        set {
            let shared = UserDefaults(suiteName: suiteName) ?? .standard
            shared.set(newValue.flatMap { try? JSONEncoder().encode($0) }, forKey: "recentWorkspace")
        }
    }

    private static var file: URL? {
        FileManager.default
            .containerURL(forSecurityApplicationGroupIdentifier: suiteName)?
            .appending(path: "share-options.json")
    }

    static func load() -> ShareOptionsCache {
        guard let file,
              let data = try? Data(contentsOf: file),
              let cache = try? JSONDecoder().decode(ShareOptionsCache.self, from: data)
        else { return ShareOptionsCache() }
        return cache
    }

    func save() {
        guard let file = Self.file,
              let data = try? JSONEncoder().encode(self)
        else { return }
        try? data.write(to: file, options: [.atomic, .completeFileProtectionUntilFirstUserAuthentication])
    }

    static func recordOptions(_ options: NewOptions, forComputer fingerprint: String) {
        var cache = load()
        cache.byComputer[fingerprint] = options
        cache.save()
    }

    static func recordWorkspaces(from home: Home, forComputer fingerprint: String) {
        var cache = load()
        cache.workspacesByComputer[fingerprint] = home.workspaces.map(CachedWorkspace.init(workspace:))
        cache.save()
    }

    static func recordWorkspaces(_ snapshots: [String: [CachedWorkspace]]) {
        guard !snapshots.isEmpty else { return }
        var cache = load()
        var changed = false
        for (fingerprint, list) in snapshots where cache.workspacesByComputer[fingerprint] != list {
            cache.workspacesByComputer[fingerprint] = list
            changed = true
        }
        if changed {
            cache.save()
        }
    }

    static func savePicks(_ picks: Picks) {
        var cache = load()
        cache.picks = picks
        cache.save()
    }
    #endif
}
