import Foundation

/// A quick question asked from a phone's home screen: in no project, as a
/// temporary chat in the computer's home folder, or as the first prompt of
/// a new worktree when the person picks a project for it.
public enum AskQuestion {
    /// A repository the computer has out, which a question may start work in.
    public struct Project: Hashable, Sendable, Identifiable {
        public var label: String
        public var folder: String
        public var id: String { folder }

        public init(label: String, folder: String) {
            self.label = label
            self.folder = folder
        }
    }

    /// The most projects the menu lists.
    static let maxProjects = 12

    /// The repositories `home` has a workspace of, once each in its order,
    /// among the `folders` the computer lets a workspace open in.
    public static func projects(_ home: Home?, folders: [String]) -> [Project] {
        guard let home else { return [] }
        var seen = Set<String>()
        let projects = home.workspaces.lazy.compactMap { workspace -> Project? in
            guard let label = workspace.worktree?.label, seen.insert(label).inserted,
                  let folder = home.checkout(ofRepository: label), folders.contains(folder)
            else { return nil }
            return Project(label: label, folder: folder)
        }
        return Array(projects.prefix(maxProjects))
    }

    /// What asks `question`: with a `project`, a new worktree of it; else a
    /// temporary chat that knows `places`, or an ordinary chat in a
    /// workspace of its own when the computer is too old to answer one
    /// (`NewOptions.asks`). `nil` when it has no home folder to offer.
    public static func request(
        _ question: String, options: NewOptions, agent: String, start: ChatStart?, project: Project?,
        branch: @autoclosure () -> String, places: @autoclosure () -> [AgentFind.Place]
    ) -> NewWorkspaceRequest? {
        let prompt = question.trimmingCharacters(in: .whitespacesAndNewlines)
        if let project {
            return NewWorkspaceRequest(cwd: project.folder, branch: branch(), agent: agent, prompt: prompt, start: start)
        }
        guard let home = options.home else { return nil }
        return NewWorkspaceRequest(
            cwd: home, agent: agent, prompt: prompt, start: start,
            title: NewWorkspaceRequest.looseTitle("", prompt: prompt), separate: true,
            find: options.asks == true ? .init(places: AgentFind.list(places()), ask: true) : nil
        )
    }

    /// The link the agent's finished answer to the last prompt is, when it
    /// is one `ScreenLink` in Markdown and nothing else: what it found, for
    /// the phone to open. `nil` while it works or waits, and for any answer
    /// with a word beside the link.
    public static func answer(in transcript: Transcript) -> (entry: EntryId, url: URL)? {
        guard transcript.status == .idle, transcript.permissions.isEmpty else { return nil }
        for entry in transcript.entries.reversed() {
            switch entry.kind {
            case let .agent(text): return link(text).map { (entry.id, $0) }
            case .user: return nil
            default: continue
            }
        }
        return nil
    }

    /// The address of `text` when it is only `[NAME](sheprd://…)`.
    static func link(_ text: String) -> URL? {
        let text = text.trimmingCharacters(in: .whitespacesAndNewlines)
        guard text.hasPrefix("["), text.hasSuffix(")"), !text.contains(where: \.isNewline),
              let middle = text.range(of: "](", options: .backwards), !text[..<middle.lowerBound].contains("](")
        else { return nil }
        let address = text[middle.upperBound...].dropLast()
        guard !address.contains(where: { $0.isWhitespace || $0 == "(" || $0 == ")" }), let url = URL(string: String(address)),
              ScreenLink.screen(url) != nil
        else { return nil }
        return url
    }
}
