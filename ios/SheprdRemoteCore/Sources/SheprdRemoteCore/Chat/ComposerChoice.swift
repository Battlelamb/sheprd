import Foundation

/// Both the + sheet and slash completion use the current chat's choices.
public struct ComposerChoice: Hashable, Sendable, Identifiable {
    public enum Tab: String, CaseIterable, Sendable {
        case commands = "Commands", shortcuts = "Shortcuts", skills = "Skills"
    }

    public let tab: Tab
    public let title: String
    public let detail: String
    public let insertion: String
    public var shortcut: TextShortcut?
    public var id: String { tab.rawValue + ":" + (shortcut?.id ?? title) }
    public var opensSession: Bool { insertion.isEmpty }

    public static func choices(commands: [SlashCommand], shortcuts: [TextShortcut],
                               session: Bool, model: Bool) -> [Self] {
        var seen = Set<String>()
        var rows: [Self] = []
        for command in commands where !command.name.isEmpty && seen.insert(command.name).inserted {
            let skill = command.name.hasPrefix("skill:")
            let title = skill ? String(command.name.dropFirst(6)) : "/" + command.name
            let detail = [command.hint, command.description].compactMap { $0 }.filter { !$0.isEmpty }.joined(separator: " · ")
            rows.append(Self(tab: skill ? .skills : .commands, title: title, detail: detail, insertion: "/\(command.name) "))
        }
        if session {
            if model && !seen.contains("model") {
                rows.append(Self(tab: .commands, title: "/model", detail: "Change the model or reasoning effort", insertion: ""))
            }
            if !seen.contains("status") {
                rows.append(Self(tab: .commands, title: "/status", detail: "Check context and usage", insertion: ""))
            }
        }
        return rows + shortcuts.map {
            Self(tab: .shortcuts, title: $0.label, detail: $0.text, insertion: $0.text, shortcut: $0)
        }
    }

    public static func slashQuery(_ draft: String) -> String? {
        guard draft.first == "/", !draft.dropFirst().contains(where: { $0.isWhitespace || $0 == "/" }) else { return nil }
        return String(draft.dropFirst())
    }

    public func matches(_ query: String, inline: Bool) -> Bool {
        query.isEmpty || title.localizedCaseInsensitiveContains(query)
            || (tab == .skills && query.contains(":") && insertion.localizedCaseInsensitiveContains(query))
            || (!inline && detail.localizedCaseInsensitiveContains(query))
    }

    /// Codex accepts these two commands only as the whole prompt.
    public func applying(to draft: String, agent: String, hasAttachments: Bool = false) -> String? {
        let query = Self.slashQuery(draft)
        if tab == .commands, agent.lowercased() == "codex", title == "/review" || title == "/compact" {
            guard !hasAttachments else { return nil }
            if draft.allSatisfy({ $0.isWhitespace }) { return insertion }
            guard let query, matches(query, inline: true) else { return nil }
        }
        if query != nil { return insertion }
        if opensSession { return draft }
        if tab == .shortcuts {
            return draft + (draft.last?.isWhitespace == false ? " " : "") + insertion
        }
        return insertion + draft
    }

    /// Normalized agent key used to match cached chat commands across display names and ids.
    public static func agentCommandKey(_ agent: String?) -> String {
        let mark = AgentMark.named(agent)
        return mark == "generic"
            ? (agent ?? "").trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
            : mark
    }

    /// Drops workspace-scoped skills (`skill:*`) when reusing commands outside the same project.
    public static func withoutSkills(_ commands: [SlashCommand]) -> [SlashCommand] {
        commands.filter { !$0.name.hasPrefix("skill:") }
    }

    /// Splits `workspaces` into `(same, other)` for `folder` and optional `repository`.
    /// When no project is known yet, all workspaces stay in `other` so project-only skills
    /// are never offered blindly.
    public static func projectWorkspaces(
        _ workspaces: [Home.Workspace],
        folder: String?,
        repository: NewSources.Repository? = nil
    ) -> (same: [Home.Workspace], other: [Home.Workspace]) {
        let target = Self.normalizedPath(folder)
        guard !target.isEmpty || repository != nil else { return ([], workspaces) }
        let direct = target.isEmpty ? [] : workspaces.filter { Self.normalizedPath($0.cwd) == target }
        let worktreeKeys = Set(direct.compactMap { $0.worktree?.key })
        var repoKeys = Set<String>()
        if let repository {
            repoKeys.insert("\(repository.host.lowercased())/\(repository.owner.lowercased())/\(repository.repo.lowercased())")
        }
        for ws in direct {
            if let gh = ws.github {
                repoKeys.insert("\(gh.host.lowercased())/\(gh.owner.lowercased())/\(gh.repo.lowercased())")
            }
        }
        let same = workspaces.filter { ws in
            if !target.isEmpty && Self.normalizedPath(ws.cwd) == target { return true }
            if let key = ws.worktree?.key, worktreeKeys.contains(key) { return true }
            if let gh = ws.github,
               repoKeys.contains("\(gh.host.lowercased())/\(gh.owner.lowercased())/\(gh.repo.lowercased())") {
                return true
            }
            return false
        }
        let sameIDs = Set(same.map(\.id))
        return (same, workspaces.filter { !sameIDs.contains($0.id) })
    }

    private static func normalizedPath(_ path: String?) -> String {
        var value = (path ?? "").trimmingCharacters(in: .whitespacesAndNewlines)
        while value.count > 1 && value.hasSuffix("/") { value.removeLast() }
        return value
    }
}
