import Foundation
import SheprdRemoteCore

/// The snapshot stays fixed while Home changes. The host compares only the
/// sections touched by the editor before saving them together.
struct LabelEdit: Encodable, Sendable {
    struct Change: Encodable, Sendable {
        let before: [String]
        let after: [String]

        init?(_ before: [String], _ after: [String]) {
            guard before != after else { return nil }
            self.before = before
            self.after = after
        }
    }

    let pane: String
    let target: String?
    let workspace: String
    let cwd: String
    let agent: Change?
    let worktree: Change?
}

struct AgentLabelDraft: Identifiable {
    var id: PaneKey { key }

    enum Scope: Int, Identifiable {
        case agent, worktree
        var id: Int { rawValue }
    }

    static let limit = 8
    static let length = 24
    let key: PaneKey
    let title: String
    let host: String
    let workspace: Home.Workspace
    let target: String?
    let original: [String]
    let library: [String]
    let count: Int
    var agent: [String]
    var shared: [String]

    init?(key: PaneKey, host: String, home: Home) {
        guard let space = home.workspaces.first(where: { w in
            w.chats.contains { $0.pane == key.pane } || w.terminals.contains { $0.agent?.pane == key.pane }
        }) else { return nil }
        if let chat = space.chats.first(where: { $0.pane == key.pane }) {
            title = chat.title
            original = chat.labels ?? []
            target = chat.labelTarget
        } else if let tab = space.terminals.first(where: { $0.agent?.pane == key.pane }) {
            title = tab.agent?.title ?? tab.label
            original = tab.agent?.labels ?? []
            target = tab.agent?.labelTarget
        } else { return nil }
        self.key = key
        self.host = host
        workspace = space
        agent = original
        shared = space.labels ?? []
        var choices = [String]()
        var seen = Set<String>()
        var agents = 0
        for w in home.workspaces {
            if w.sharesLabels(with: space) {
                agents += w.chats.count + w.terminals.filter { $0.agent != nil }.count
            }
            let tags = (w.labels ?? []) + w.chats.flatMap { $0.labels ?? [] } + w.terminals.flatMap { $0.agent?.labels ?? [] }
            for name in tags where seen.insert(name.lowercased()).inserted { choices.append(name) }
        }
        library = choices.sorted { $0.localizedStandardCompare($1) == .orderedAscending }
        count = agents
    }

    var canShare: Bool { workspace.sharesLabels(with: workspace) }

    subscript(_ scope: Scope) -> [String] {
        get { scope == .agent ? agent : shared }
        set {
            if scope == .agent { agent = newValue } else { shared = newValue }
        }
    }

    var edit: LabelEdit? {
        let single = LabelEdit.Change(original, agent)
        let group = LabelEdit.Change(workspace.labels ?? [], shared)
        guard single != nil || group != nil else { return nil }
        return LabelEdit(pane: key.pane, target: target, workspace: workspace.id, cwd: workspace.cwd,
                         agent: single, worktree: group)
    }

    static func clean(_ input: String) -> String? {
        guard !input.unicodeScalars.contains(where: { $0.properties.generalCategory == .control }) else { return nil }
        let name = input.split(whereSeparator: \.isWhitespace).joined(separator: " ")
        return (1...length).contains(name.unicodeScalars.count) ? name : nil
    }

    func suggestions(for scope: Scope, matching query: String) -> [String] {
        var used = Set(self[scope].map { $0.lowercased() })
        let search = Self.clean(query) ?? query.trimmingCharacters(in: .whitespacesAndNewlines)
        return (library + agent + shared).filter {
            used.insert($0.lowercased()).inserted && (search.isEmpty || $0.localizedCaseInsensitiveContains(search))
        }
    }

    /// Demo mode uses an in-memory Home instead of a remote computer.
    func apply(to home: inout Home) {
        for index in home.workspaces.indices {
            var w = home.workspaces[index]
            if w.sharesLabels(with: workspace) { w.labels = shared }
            if let chat = w.chats.firstIndex(where: { $0.pane == key.pane }) { w.chats[chat].labels = agent }
            if let tab = w.terminals.firstIndex(where: { $0.agent?.pane == key.pane }) { w.terminals[tab].agent?.labels = agent }
            home.workspaces[index] = w
        }
    }
}

private extension Home.Workspace {
    // Labels follow the checkout folder within a distribution, not the Git
    // repository (whose key is shared by *different* worktrees).
    var labelFolder: String? {
        let local = id.hasPrefix("herdr:") ? String(id.split(separator: ":", maxSplits: 2).last ?? "") : id
        guard local != "core:terminals", local != "tmux:chats", !cwd.isEmpty, cwd.utf8.count <= 4096,
              !cwd.unicodeScalars.contains(where: { $0.properties.generalCategory == .control }) else { return nil }
        return cwd
    }

    private var distribution: Substring? {
        guard id.hasPrefix("herdr:") else { return nil }
        return id.split(separator: ":", maxSplits: 2).dropFirst().first?.split(separator: "@", maxSplits: 1).dropFirst().first
    }

    func sharesLabels(with other: Home.Workspace) -> Bool {
        guard let folder = labelFolder, folder == other.labelFolder else { return false }
        return distribution == other.distribution
    }
}

extension Home.Workspace {
    /// Use the same whole-name comparison as the row's label pills.
    func matchesAgentLabel(_ filter: String?, agent: [String]?) -> Bool {
        guard let filter else { return true }
        let key = filter.lowercased()
        return agent?.contains { $0.lowercased() == key } == true || labels?.contains { $0.lowercased() == key } == true
    }
}
