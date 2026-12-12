import Foundation

/// What the last workspace a phone made on a computer was made with
/// (`recent_workspace` in its home, `PUT /api/v2/new/recent`). Its branch,
/// title, and prompt were its own and are not kept.
public struct RecentWorkspace: Codable, Hashable, Sendable {
    public var folder: String
    /// The repository of `folder`, by the name every computer knows it by.
    public var project: String
    /// What it started from: `folder`, `new_branch`, `branch`, `pull`,
    /// `issue`, or `checkout`. Text, so a name from a newer app does not
    /// cost the home it came in.
    public var start: String
    /// `NewWorkspaceRequest.Opens` as text, for the same reason.
    public var opens: String
    public var agent: String
    public var backend: String?
    public var terminal: String?
    /// The computer was chosen for its room, not by name.
    public var leastBusy: Bool
    /// When it was made: by the computer's clock once it has answered.
    public var updatedMs: UInt64

    enum CodingKeys: String, CodingKey {
        case folder, project, start, opens, agent, backend, terminal
        case leastBusy = "least_busy"
        case updatedMs = "updated_ms"
    }

    public init(folder: String, project: String, start: String, opens: String, agent: String, leastBusy: Bool = false, updatedMs: UInt64, backend: String? = nil, terminal: String? = nil) {
        self.folder = folder
        self.project = project
        self.start = start
        self.opens = opens
        self.agent = agent
        self.backend = backend
        self.terminal = terminal
        self.leastBusy = leastBusy
        self.updatedMs = updatedMs
    }

    /// A workspace made on one computer, by the id this phone has there.
    /// That id is this phone's own, so computers are not told it.
    public struct Made: Codable, Hashable, Sendable {
        public var device: String
        public var workspace: RecentWorkspace

        public init(device: String, workspace: RecentWorkspace) {
            self.device = device
            self.workspace = workspace
        }

        /// The folder to offer on `device`: the same one on the same
        /// computer, else where that computer has the project. Nil when it
        /// no longer offers either.
        public func folder(on device: String, options: NewOptions, home: Home?) -> String? {
            let offered = options.folders
            if device == self.device, offered.contains(workspace.folder) { return workspace.folder }
            if let checkout = home?.checkout(ofRepository: workspace.project), offered.contains(checkout) { return checkout }
            return offered.first { URL(filePath: $0).lastPathComponent == workspace.project }
        }
    }

    /// The last workspace made from any phone: the latest of those the
    /// computers tell of and `local`, kept here for computers too old to.
    public static func latest(local: Made?, homes: [(device: String, home: Home?)]) -> Made? {
        let told = homes.compactMap { device, home in
            home?.recentWorkspace.map { Made(device: device, workspace: $0) }
        }
        return (told + [local].compactMap(\.self)).max { $0.workspace.updatedMs < $1.workspace.updatedMs }
    }
}
