import Observation
import SheprdRemoteCore
import SwiftUI
import UIKit

/// What Workspaces shows, as its toolbar and empty state need it. Updated
/// only when a value changes so live fleet reports never rebuild the
/// surrounding SwiftUI view tree.
@MainActor
@Observable
final class WorkspacesSummary {
    private(set) var machineIDs: [String] = []
    private(set) var hasMachines = false
    private(set) var showsTagFilter = false
    private(set) var isEmpty = false

    func update(machineIDs: [String], hasMachines: Bool, showsTagFilter: Bool, isEmpty: Bool) {
        if self.machineIDs != machineIDs { self.machineIDs = machineIDs }
        if self.hasMachines != hasMachines { self.hasMachines = hasMachines }
        if self.showsTagFilter != showsTagFilter { self.showsTagFilter = showsTagFilter }
        if self.isEmpty != isEmpty { self.isEmpty = isEmpty }
    }
}

/// The status mark a workspace row displays on its leading edge.
enum WorkspaceMarkKind: Equatable {
    case blocked
    case working
    case done
    case idle
    case none
}

/// One workspace row's precomputed display data.
struct WorkspaceRowData: Equatable {
    let id: String
    let key: WorkspaceKey
    let title: String
    let monospacedTitle: Bool
    let counts: String?
    let mark: WorkspaceMarkKind
    let uncommitted: Bool
    let pullRequest: Home.PullRequest?
    let unopenedCommits: Int?
    let accessibilityLabel: String

    static func make(
        device: String,
        workspace: Home.Workspace,
        repositoryLabel: String,
        pullRequest: Home.PullRequest?
    ) -> WorkspaceRowData {
        let ownBranch: String? = if workspace.worktree?.linked != true, workspace.label == repositoryLabel {
            workspace.branch
        } else {
            nil
        }
        let title = ownBranch ?? workspace.label
        let monospacedTitle = ownBranch != nil
        let agents = workspace.chats.count + workspace.terminals.filter { $0.agent != nil }.count
        let counts: String? = if agents > 0 {
            {
                let shells = workspace.terminals.filter { $0.agent == nil }.count
                let text = agents == 1 ? "1 agent" : "\(agents) agents"
                return switch shells {
                case 0: text
                case 1: "\(text) · 1 terminal"
                default: "\(text) · \(shells) terminals"
                }
            }()
        } else {
            nil
        }
        let mark: WorkspaceMarkKind = if workspace.asking {
            .blocked
        } else {
            switch workspace.status {
            case .blocked: .blocked
            case .working: .working
            case .done: .done
            case .idle: .idle
            case .unknown, nil: .none
            }
        }
        let unopened = pullRequest == nil ? workspace.unopenedCommits : nil
        var parts: [String] = [title]
        switch mark {
        case .blocked: parts.append("Needs you")
        case .working: parts.append("Working")
        case .done: parts.append("Done")
        case .idle: parts.append("Idle")
        case .none: break
        }
        if let counts { parts.append(counts) }
        if workspace.uncommitted == true { parts.append("Uncommitted changes") }
        if let pullRequest {
            parts.append("Pull request \(pullRequest.number), \(pullRequest.tone.label)")
        } else if let unopened {
            parts.append(unopened == 1 ? "1 commit, no pull request" : "\(unopened) commits, no pull request")
        }
        return WorkspaceRowData(
            id: "ws/\(device)/\(workspace.id)",
            key: WorkspaceKey(device: device, workspace: workspace.id),
            title: title,
            monospacedTitle: monospacedTitle,
            counts: counts,
            mark: mark,
            uncommitted: workspace.uncommitted == true,
            pullRequest: pullRequest,
            unopenedCommits: unopened,
            accessibilityLabel: parts.joined(separator: ", ")
        )
    }
}

/// One pairing host row under a computer section.
struct HostRowData: Equatable {
    let id: String
    let computer: Computer
    let host: HostLink
    let detail: String
    let failed: Bool
    let actionTitle: String?
    let posting: Bool

    static func == (lhs: HostRowData, rhs: HostRowData) -> Bool {
        lhs.id == rhs.id && lhs.host == rhs.host && lhs.detail == rhs.detail
            && lhs.failed == rhs.failed && lhs.actionTitle == rhs.actionTitle && lhs.posting == rhs.posting
    }
}

/// Live status row for a DigitalOcean VM currently being created or whose setup failed.
struct DeployingRowData: Equatable {
    let id: String
    let title: String
    let subtitle: String
    let progress: Double?
    let elapsed: String?
    let failed: Bool
    let accessibilityLabel: String
}

/// What tapping an empty computer's status row opens.
enum EmptyMachineAction: Equatable {
    case newWorkspace(device: String)
    case openDetails(device: String)
    case pairAgain
}

/// Status/action row shown under an uncollapsed computer that has no workspaces yet.
struct EmptyMachineRowData: Equatable {
    let id: String
    let device: String
    let title: String
    let subtitle: String
    let action: EmptyMachineAction
    let accessibilityLabel: String
}

/// A row in the Workspaces table.
enum WorkspacesRowItem: Equatable {
    case workspace(WorkspaceRowData)
    case host(HostRowData)
    case deploying(DeployingRowData)
    case emptyMachine(EmptyMachineRowData)

    var id: String {
        switch self {
        case let .workspace(row): row.id
        case let .host(row): row.id
        case let .deploying(row): row.id
        case let .emptyMachine(row): row.id
        }
    }
}

/// Header data for a DigitalOcean VM being deployed.
struct DeployingHeaderData: Equatable {
    let id: String
    let name: String
    let detail: String
    let failed: Bool
}

/// One computer's section header data.
struct MachineHeaderData: Equatable {
    let id: String
    let device: String
    let computer: Computer
    let displayName: String
    let collapsed: Bool
    let isRemoteHost: Bool
    let status: LinkStatus
    let presentedStatus: LinkStatus
    let waiting: Int
    let cpu: Int?
    let memory: Int?
    let held: String?
    let tags: [String]

    static func == (lhs: MachineHeaderData, rhs: MachineHeaderData) -> Bool {
        lhs.id == rhs.id && lhs.displayName == rhs.displayName && lhs.collapsed == rhs.collapsed
            && lhs.isRemoteHost == rhs.isRemoteHost && lhs.status == rhs.status
            && lhs.presentedStatus == rhs.presentedStatus && lhs.waiting == rhs.waiting
            && lhs.cpu == rhs.cpu && lhs.memory == rhs.memory && lhs.held == rhs.held
            && lhs.tags == rhs.tags && lhs.computer.presence == rhs.computer.presence
    }
}

/// One repository's section header data.
struct RepoHeaderData: Equatable {
    let id: String
    let device: String
    let label: String
    let ownCheckoutCwd: String?
    let ownCheckoutSession: String?
}

/// A section header kind in the Workspaces table.
enum WorkspacesSectionKind: Equatable {
    case deploying(DeployingHeaderData)
    case machine(MachineHeaderData)
    case session(id: String, name: String)
    case repository(RepoHeaderData)

    var id: String {
        switch self {
        case let .deploying(data): data.id
        case let .machine(data): data.id
        case let .session(id, _): id
        case let .repository(data): data.id
        }
    }

    var indexLabel: String? {
        switch self {
        case let .deploying(data): data.name.first.map { String($0).uppercased() }
        case let .machine(data): data.displayName.first.map { String($0).uppercased() }
        case .session, .repository: "•"
        }
    }
}

struct WorkspacesSection {
    let kind: WorkspacesSectionKind
    let rows: [String]
    var id: String { kind.id }
}

struct WorkspacesSectionArrangement: Equatable {
    let id: String
    let rows: [String]
}

struct WorkspacesListState {
    var sections: [WorkspacesSection] = []
    var sectionByID: [String: WorkspacesSectionKind] = [:]
    var rows: [String: WorkspacesRowItem] = [:]
    var arrangement: [WorkspacesSectionArrangement] = []
    var unseparated: Set<String> = []
    var openWorkspaces = 0
    var machineIDs: [String] = []

    /// Builds a fresh snapshot from the current model state.
    @MainActor
    static func build(model: AppModel) -> WorkspacesListState {
        let shown = model.tagFilter.shown(among: model.shownComputers)
        let machines = model.fleet.machines.filter { shown.contains($0.computer.device) }
        var state = WorkspacesListState()
        state.machineIDs = machines.map(\.id)

        if let entry = model.serverDeploy.workspaceEntry {
            let sectionID = "deploy-section/\(entry.id)"
            let rowID = "deploy-row/\(entry.id)"
            let header: DeployingHeaderData
            let row: DeployingRowData
            switch entry {
            case let .deploying(pending):
                let detail = "\(pending.region) · \(pending.sizeSlug)"
                let subtitle: String = switch pending.step {
                case let .bootingAndInstalling(ip, _, _), let .waitingForServer(ip, _, _):
                    "IP \(ip) · Tap for live progress"
                default:
                    "DigitalOcean · Tap for live progress"
                }
                header = DeployingHeaderData(id: sectionID, name: pending.name, detail: detail, failed: false)
                row = DeployingRowData(
                    id: rowID,
                    title: pending.step.title,
                    subtitle: subtitle,
                    progress: pending.step.progress,
                    elapsed: "\(pending.elapsedSeconds)s",
                    failed: false,
                    accessibilityLabel: "\(pending.name), \(pending.step.title), \(pending.elapsedSeconds) seconds"
                )
            case let .failed(failed):
                header = DeployingHeaderData(
                    id: sectionID,
                    name: failed.name,
                    detail: "\(failed.region) · \(failed.sizeSlug)",
                    failed: true
                )
                row = DeployingRowData(
                    id: rowID,
                    title: "Server setup failed",
                    subtitle: failed.message,
                    progress: nil,
                    elapsed: nil,
                    failed: true,
                    accessibilityLabel: "\(failed.name), Server setup failed, \(failed.message)"
                )
            }
            let kind = WorkspacesSectionKind.deploying(header)
            state.rows[rowID] = .deploying(row)
            state.unseparated.insert(rowID)
            state.sections.append(WorkspacesSection(kind: kind, rows: [rowID]))
            state.sectionByID[sectionID] = kind
            state.arrangement.append(WorkspacesSectionArrangement(id: sectionID, rows: [rowID]))
        }

        if let entry = model.sshInstall.workspaceEntry {
            let sectionID = "ssh-section/\(entry.id)"
            let rowID = "ssh-row/\(entry.id)"
            let header: DeployingHeaderData
            let row: DeployingRowData
            switch entry {
            case let .installing(pending):
                header = DeployingHeaderData(id: sectionID, name: pending.target, detail: "SSH host", failed: false)
                row = DeployingRowData(
                    id: rowID,
                    title: pending.title,
                    subtitle: pending.subtitle,
                    progress: pending.progress,
                    elapsed: "\(pending.elapsedSeconds)s",
                    failed: false,
                    accessibilityLabel: "\(pending.target), \(pending.title), \(pending.elapsedSeconds) seconds"
                )
            case let .failed(failed):
                header = DeployingHeaderData(id: sectionID, name: failed.target, detail: "SSH host", failed: true)
                row = DeployingRowData(
                    id: rowID,
                    title: "SSH install failed",
                    subtitle: failed.message,
                    progress: nil,
                    elapsed: nil,
                    failed: true,
                    accessibilityLabel: "\(failed.target), SSH install failed, \(failed.message)"
                )
            }
            let kind = WorkspacesSectionKind.deploying(header)
            state.rows[rowID] = .deploying(row)
            state.unseparated.insert(rowID)
            state.sections.append(WorkspacesSection(kind: kind, rows: [rowID]))
            state.sectionByID[sectionID] = kind
            state.arrangement.append(WorkspacesSectionArrangement(id: sectionID, rows: [rowID]))
        }

        for machine in machines {
            let collapsed = model.collapsed.computers.contains(machine.id)
            let displayName = model.displayName(machine.computer)
            let workspaceCount = machine.home?.workspaces.count ?? 0
            if !collapsed { state.openWorkspaces += workspaceCount }
            let held: String? = if collapsed, workspaceCount > 0 {
                workspaceCount == 1 ? "1 workspace" : "\(workspaceCount) workspaces"
            } else {
                nil
            }
            let isCloudOrRemote = machine.computer.via != nil
                || (machine.computer.origins.isEmpty && machine.computer.relay != nil)
            let machineData = MachineHeaderData(
                id: "machine/\(machine.id)",
                device: machine.id,
                computer: machine.computer,
                displayName: displayName,
                collapsed: collapsed,
                isRemoteHost: isCloudOrRemote,
                status: machine.status,
                presentedStatus: machine.presentedStatus,
                waiting: machine.home?.waiting ?? 0,
                cpu: machine.home?.load?.cpu,
                memory: machine.home?.load?.memory,
                held: held,
                tags: machine.computer.tags
            )

            var sectionRows: [String] = []
            if !collapsed {
                let hostLinks = model.hostLinks.rows(machine.computer)
                for host in hostLinks {
                    let waiting = model.hostLinks.pairings[machine.computer.fingerprint]?.pending[host.host] != nil
                    let actionTitle: String? = if waiting {
                        nil
                    } else {
                        switch host.state {
                        case .offered, .paired: "Pair"
                        case .failed: "Retry"
                        case .allowed, .asking, .pending: nil
                        }
                    }
                    let posting = model.hostLinks.posting.contains(.init(computer: machine.computer.fingerprint, host: host.host))
                    let detail = host.state.isPaired ? "Not on this phone" : host.state.summary
                    let failed = if case .failed = host.state { true } else { false }
                    let row = HostRowData(
                        id: "host/\(machine.computer.fingerprint)/\(host.host)",
                        computer: machine.computer,
                        host: host,
                        detail: detail,
                        failed: failed,
                        actionTitle: actionTitle,
                        posting: posting
                    )
                    sectionRows.append(row.id)
                    state.rows[row.id] = .host(row)
                }
                if sectionRows.isEmpty, workspaceCount == 0 {
                    let emptyRow = Self.emptyMachineRow(for: machine, displayName: displayName)
                    sectionRows.append(emptyRow.id)
                    state.rows[emptyRow.id] = .emptyMachine(emptyRow)
                }
            }
            if let last = sectionRows.last { state.unseparated.insert(last) }
            let machineKind = WorkspacesSectionKind.machine(machineData)
            state.sections.append(WorkspacesSection(kind: machineKind, rows: sectionRows))
            state.sectionByID[machineKind.id] = machineKind
            state.arrangement.append(WorkspacesSectionArrangement(id: machineKind.id, rows: sectionRows))

            guard !collapsed else { continue }
            for (groupIndex, group) in (machine.home?.sessionGroups ?? []).enumerated() {
                if let name = group.name {
                    let sessionID = "session/\(machine.id)/\(groupIndex)/\(name)"
                    let sessionKind = WorkspacesSectionKind.session(id: sessionID, name: name)
                    state.sections.append(WorkspacesSection(kind: sessionKind, rows: []))
                    state.sectionByID[sessionID] = sessionKind
                    state.arrangement.append(WorkspacesSectionArrangement(id: sessionID, rows: []))
                }
                for repository in group.repositories {
                    let own = repository.ownCheckout
                    let repoID = "repo/\(machine.id)/\(group.name ?? "")/\(repository.id)"
                    let repoData = RepoHeaderData(
                        id: repoID,
                        device: machine.id,
                        label: repository.label,
                        ownCheckoutCwd: own?.cwd,
                        ownCheckoutSession: own?.session
                    )
                    var wsIDs: [String] = []
                    for workspace in repository.workspaces {
                        let badge = GitHubDirect.shared.badge(for: workspace)
                        let row = WorkspaceRowData.make(
                            device: machine.id,
                            workspace: workspace,
                            repositoryLabel: repository.label,
                            pullRequest: badge
                        )
                        wsIDs.append(row.id)
                        state.rows[row.id] = .workspace(row)
                    }
                    if let last = wsIDs.last { state.unseparated.insert(last) }
                    let repoKind = WorkspacesSectionKind.repository(repoData)
                    state.sections.append(WorkspacesSection(kind: repoKind, rows: wsIDs))
                    state.sectionByID[repoID] = repoKind
                    state.arrangement.append(WorkspacesSectionArrangement(id: repoID, rows: wsIDs))
                }
            }
        }
        return state
    }

    private static func emptyMachineRow(for machine: Fleet.Machine, displayName: String) -> EmptyMachineRowData {
        let id = "empty/\(machine.id)"
        switch machine.presentedStatus {
        case .online:
            return EmptyMachineRowData(
                id: id,
                device: machine.id,
                title: "No workspaces yet",
                subtitle: "Tap to open a chat or terminal",
                action: .newWorkspace(device: machine.id),
                accessibilityLabel: "\(displayName), No workspaces yet, tap to open a chat or terminal"
            )
        case .connecting:
            return EmptyMachineRowData(
                id: id,
                device: machine.id,
                title: "Connecting…",
                subtitle: "Tap for connection details",
                action: .openDetails(device: machine.id),
                accessibilityLabel: "\(displayName), Connecting, tap for connection details"
            )
        case .offline:
            return EmptyMachineRowData(
                id: id,
                device: machine.id,
                title: "Offline",
                subtitle: "Tap for connection details",
                action: .openDetails(device: machine.id),
                accessibilityLabel: "\(displayName), Offline, tap for connection details"
            )
        case .revoked:
            return EmptyMachineRowData(
                id: id,
                device: machine.id,
                title: "Unpaired",
                subtitle: "Tap to pair again",
                action: .pairAgain,
                accessibilityLabel: "\(displayName), Unpaired, tap to pair again"
            )
        case .relayBanned:
            return EmptyMachineRowData(
                id: id,
                device: machine.id,
                title: "Relay ban",
                subtitle: "Tap for connection details",
                action: .openDetails(device: machine.id),
                accessibilityLabel: "\(displayName), Relay ban, tap for connection details"
            )
        case .outdated:
            return EmptyMachineRowData(
                id: id,
                device: machine.id,
                title: "Needs a newer Sheprd",
                subtitle: "Tap for details",
                action: .openDetails(device: machine.id),
                accessibilityLabel: "\(displayName), Needs a newer Sheprd, tap for details"
            )
        }
    }
}

/// Shared fonts and pre-rendered bitmaps for Workspaces rows and headers.
@MainActor
final class WorkspacesStyle {
    let traits: UITraitCollection
    let art: HomeRowArt
    let title: UIFont
    let titleMono: UIFont
    let counts: UIFont
    let pillFont: UIFont
    let tagFont: UIFont
    let machineTitle: UIFont
    let repoTitle: UIFont
    let caption2: UIFont
    let caption2Bold: UIFont
    let caption2Mono: UIFont
    let waitingFont: UIFont
    let chevronImage: UIImage?
    let uncommittedImage: UIImage
    let chevronRightSmall: UIImage?
    let chevronDownSmall: UIImage?
    let laptopIcon: UIImage?
    let serverIcon: UIImage?
    let sessionIcon: UIImage?
    let onlineDot: UIImage
    let offlineIcon: UIImage?
    let revokedIcon: UIImage?
    let outdatedIcon: UIImage?
    let banIcon: UIImage?

    private var marks: [WorkspaceMarkKind: UIImage] = [:]
    private var avatars: [String: UIImage] = [:]
    private var waitingPills: [Int: UIImage] = [:]
    private var tagPills: [String: UIImage] = [:]

    /// Single-line and two-line workspace row heights, precomputed once per trait collection.
    let singleRowHeight: CGFloat
    let doubleRowHeight: CGFloat
    let repoHeaderHeight: CGFloat
    let sessionHeaderHeight: CGFloat
    let machineLine1Height: CGFloat
    let machineLoadHeight: CGFloat
    let tagPillHeight: CGFloat

    init(traits: UITraitCollection) {
        self.traits = traits
        art = HomeRowArt(traits: traits)
        title = .preferredFont(forTextStyle: .body, compatibleWith: traits)
        titleMono = .monospacedSystemFont(ofSize: title.pointSize, weight: .regular)
        counts = .preferredFont(forTextStyle: .caption1, compatibleWith: traits)
        pillFont = .monospacedDigitSystemFont(ofSize: counts.pointSize, weight: .semibold)
        tagFont = Self.weighted(counts, .semibold)
        machineTitle = .preferredFont(forTextStyle: .headline, compatibleWith: traits)
        let sub = UIFont.preferredFont(forTextStyle: .subheadline, compatibleWith: traits)
        repoTitle = Self.weighted(sub, .semibold)
        let cap2 = UIFont.preferredFont(forTextStyle: .caption2, compatibleWith: traits)
        caption2 = cap2
        caption2Bold = Self.weighted(cap2, .semibold)
        caption2Mono = .monospacedDigitSystemFont(ofSize: cap2.pointSize, weight: .regular)
        waitingFont = Self.weighted(counts, .semibold)
        let footnote = UIFont.preferredFont(forTextStyle: .footnote, compatibleWith: traits)
        chevronImage = art.painted("chevron.right", font: footnote, color: .tertiaryLabel, weight: .semibold)
        chevronRightSmall = art.painted("chevron.right", font: counts, color: .secondaryLabel, weight: .bold)
        chevronDownSmall = art.painted("chevron.down", font: counts, color: .secondaryLabel, weight: .bold)
        laptopIcon = art.painted("laptopcomputer", font: machineTitle, color: .label)
        serverIcon = art.painted("server.rack", font: machineTitle, color: .label)
        sessionIcon = art.painted("rectangle.stack", font: repoTitle, color: .secondaryLabel)
        offlineIcon = art.painted("wifi.slash", font: machineTitle, color: .secondaryLabel)
        revokedIcon = art.painted("exclamationmark.triangle", font: machineTitle, color: .systemRed)
        outdatedIcon = art.painted("arrow.up.circle", font: machineTitle, color: .systemOrange)
        banIcon = art.painted("nosign", font: counts, color: .systemRed)
        uncommittedImage = Self.makeUncommitted(traits: traits)
        onlineDot = Self.makeCircle(diameter: Tokens.Size.unreadDot, fill: UIColor(Home.AgentStatus.idle.color), stroke: nil, traits: traits)

        let vPad: CGFloat = 11
        let titleH = ceil(title.lineHeight)
        let countsH = ceil(counts.lineHeight)
        singleRowHeight = max(44, titleH + vPad * 2)
        doubleRowHeight = max(44, titleH + 1 + countsH + vPad * 2)
        repoHeaderHeight = max(28, ceil(repoTitle.lineHeight) + 10)
        sessionHeaderHeight = max(24, ceil(repoTitle.lineHeight) + 8)
        machineLine1Height = max(24, ceil(machineTitle.lineHeight))
        machineLoadHeight = max(16, ceil(cap2.lineHeight))
        tagPillHeight = ceil(counts.lineHeight) + 4
    }

    func markImage(_ kind: WorkspaceMarkKind) -> UIImage {
        if let image = marks[kind] { return image }
        let image: UIImage = switch kind {
        case .blocked:
            Self.makeCircle(diameter: 10, fill: UIColor(Home.AgentStatus.blocked.color), stroke: nil, traits: traits)
        case .working:
            Self.makeWorkingOrbit(diameter: 10, color: UIColor(Home.AgentStatus.working.color), traits: traits)
        case .done:
            Self.makeCircle(diameter: 10, fill: UIColor(Home.AgentStatus.done.color), stroke: nil, traits: traits)
        case .idle:
            Self.makeCircle(diameter: 10, fill: nil, stroke: UIColor(Home.AgentStatus.idle.color), traits: traits)
        case .none:
            Self.makeCircle(diameter: 10, fill: nil, stroke: .tertiaryLabel, traits: traits)
        }
        marks[kind] = image
        return image
    }

    func pullRequestPill(_ pr: Home.PullRequest) -> UIImage {
        art.pill("#\(pr.number)", font: pillFont, color: UIColor(pr.tone.color), ink: UIColor(pr.tone.ink), horizontal: Tokens.Space.m, vertical: 2, symbol: pr.tone.symbol)
    }

    func unopenedPill() -> UIImage {
        art.pill("+PR", font: pillFont, color: UIColor(Home.PullRequest.Tone.waiting.color), ink: UIColor(Home.PullRequest.Tone.waiting.ink), horizontal: Tokens.Space.m, vertical: 2)
    }

    func tagPill(_ tag: String) -> UIImage {
        if let image = tagPills[tag] { return image }
        let image = art.pill(tag, font: tagFont, color: UIColor(RepositoryAvatar.tint(tag)), ink: UIColor(Tokens.repoInk(for: tag)), horizontal: 7, vertical: 2)
        tagPills[tag] = image
        return image
    }

    func waitingPill(_ count: Int) -> UIImage {
        if let image = waitingPills[count] { return image }
        let text = count == 1 ? "1 needs you" : "\(count) need you"
        let attrs: [NSAttributedString.Key: Any] = [.font: waitingFont, .foregroundColor: UIColor.white]
        let measured = (text as NSString).size(withAttributes: attrs)
        let size = CGSize(width: ceil(measured.width) + 16, height: ceil(waitingFont.lineHeight) + 4)
        let format = UIGraphicsImageRendererFormat(for: traits)
        format.opaque = false
        let bg = UIColor(Home.AgentStatus.blocked.color).resolvedColor(with: traits)
        let image = UIGraphicsImageRenderer(size: size, format: format).image { _ in
            bg.setFill()
            UIBezierPath(roundedRect: CGRect(origin: .zero, size: size), cornerRadius: size.height / 2).fill()
            (text as NSString).draw(at: CGPoint(x: 8, y: 2), withAttributes: attrs)
        }
        waitingPills[count] = image
        return image
    }

    func repoAvatar(_ label: String, side: CGFloat = 20) -> UIImage {
        if let image = avatars[label] { return image }
        let initial = label.first.map { String($0).uppercased() } ?? "?"
        let tint = UIColor(Tokens.repoSolid(for: label))
        let format = UIGraphicsImageRendererFormat(for: traits)
        format.opaque = false
        let font = UIFont.systemFont(ofSize: side * 0.55, weight: .bold)
        let roundedFont: UIFont = font.fontDescriptor.withDesign(.rounded).map { UIFont(descriptor: $0, size: side * 0.55) } ?? font
        let image = UIGraphicsImageRenderer(size: CGSize(width: side, height: side), format: format).image { ctx in
            let rect = CGRect(x: 0, y: 0, width: side, height: side)
            let path = UIBezierPath(roundedRect: rect, cornerRadius: side * 0.3)
            path.addClip()
            tint.setFill()
            ctx.fill(rect)
            let attrs: [NSAttributedString.Key: Any] = [.font: roundedFont, .foregroundColor: UIColor.white]
            let size = (initial as NSString).size(withAttributes: attrs)
            (initial as NSString).draw(at: CGPoint(x: (side - size.width) / 2, y: (side - size.height) / 2), withAttributes: attrs)
        }
        avatars[label] = image
        return image
    }

    /// Exact height for a machine header at `width`.
    func machineHeaderHeight(_ data: MachineHeaderData, width: CGFloat) -> CGFloat {
        var height: CGFloat = 8 + machineLine1Height
        if data.cpu != nil || data.held != nil {
            height += 4 + machineLoadHeight
        }
        if !data.tags.isEmpty {
            let available = max(width - 44, 80)
            var x: CGFloat = 0
            var rows = 1
            for tag in data.tags {
                let w = tagPill(tag).size.width
                if x > 0, x + 4 + w > available {
                    rows += 1
                    x = w
                } else {
                    x = x == 0 ? w : x + 4 + w
                }
            }
            height += 4 + CGFloat(rows) * tagPillHeight + CGFloat(rows - 1) * 4
        }
        height += 8
        return ceil(height)
    }

    /// Exact height for a deploying server section header.
    var deployingHeaderHeight: CGFloat {
        ceil(8 + machineLine1Height + 4 + machineLoadHeight + 8)
    }

    /// Exact height for a deploying server status row (with progress bar or failure copy).
    var deployingRowHeight: CGFloat {
        max(68, ceil(title.lineHeight) + ceil(counts.lineHeight) + 34)
    }

    private static func makeCircle(diameter: CGFloat, fill: UIColor?, stroke: UIColor?, traits: UITraitCollection) -> UIImage {
        let format = UIGraphicsImageRendererFormat(for: traits)
        format.opaque = false
        return UIGraphicsImageRenderer(size: CGSize(width: diameter, height: diameter), format: format).image { _ in
            if let fill {
                fill.resolvedColor(with: traits).setFill()
                UIBezierPath(ovalIn: CGRect(x: 0, y: 0, width: diameter, height: diameter)).fill()
            }
            if let stroke {
                let lw: CGFloat = 1.5
                stroke.resolvedColor(with: traits).setStroke()
                let path = UIBezierPath(ovalIn: CGRect(x: lw / 2, y: lw / 2, width: diameter - lw, height: diameter - lw))
                path.lineWidth = lw
                path.stroke()
            }
        }
    }

    private static func makeWorkingOrbit(diameter: CGFloat, color: UIColor, traits: UITraitCollection) -> UIImage {
        let format = UIGraphicsImageRendererFormat(for: traits)
        format.opaque = false
        let resolved = color.resolvedColor(with: traits)
        return UIGraphicsImageRenderer(size: CGSize(width: diameter, height: diameter), format: format).image { _ in
            let lw: CGFloat = 1.6
            let center = CGPoint(x: diameter / 2, y: diameter / 2)
            let radius = (diameter - lw) / 2
            resolved.withAlphaComponent(0.25).setStroke()
            let track = UIBezierPath(ovalIn: CGRect(x: lw / 2, y: lw / 2, width: diameter - lw, height: diameter - lw))
            track.lineWidth = lw
            track.stroke()
            resolved.setStroke()
            let arc = UIBezierPath(arcCenter: center, radius: radius, startAngle: -.pi / 2, endAngle: .pi / 4, clockwise: true)
            arc.lineWidth = lw
            arc.lineCapStyle = .round
            arc.stroke()
        }
    }

    private static func makeUncommitted(traits: UITraitCollection, side: CGFloat = 20) -> UIImage {
        let format = UIGraphicsImageRendererFormat(for: traits)
        format.opaque = false
        let yellow = UIColor(Home.PullRequest.Tone.waiting.color).resolvedColor(with: traits)
        let config = UIImage.SymbolConfiguration(pointSize: side * 0.55, weight: .semibold)
        let pencil = UIImage(systemName: "pencil", withConfiguration: config)
        return UIGraphicsImageRenderer(size: CGSize(width: side, height: side), format: format).image { _ in
            let rect = CGRect(x: 0, y: 0, width: side, height: side)
            let radius = side * 0.28
            yellow.withAlphaComponent(0.15).setFill()
            UIBezierPath(roundedRect: rect, cornerRadius: radius).fill()
            yellow.withAlphaComponent(0.55).setStroke()
            let stroke = UIBezierPath(roundedRect: rect.insetBy(dx: 0.5, dy: 0.5), cornerRadius: radius - 0.5)
            stroke.lineWidth = 1
            stroke.stroke()
            if let pencil {
                let s = pencil.size
                pencil.withTintColor(yellow, renderingMode: .alwaysOriginal)
                    .draw(at: CGPoint(x: (side - s.width) / 2, y: (side - s.height) / 2))
            }
        }
    }

    private static func weighted(_ font: UIFont, _ weight: UIFont.Weight) -> UIFont {
        let descriptor = font.fontDescriptor.addingAttributes([.traits: [UIFontDescriptor.TraitKey.weight: weight]])
        return UIFont(descriptor: descriptor, size: font.pointSize)
    }
}
