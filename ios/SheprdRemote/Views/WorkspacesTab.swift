import SheprdRemoteCore
import SwiftUI

/// One workspace of one computer, which the Workspaces tab opens.
struct WorkspaceKey: Codable, Hashable, Identifiable {
    let device: String
    let workspace: String

    var id: Self { self }
}

/// How a chat screen's Space pill opens its workspace.
enum WorkspaceDestination: Sendable {
    /// Separate window or stack with `.withRoutes()`: push the workspace route
    /// onto the current `NavigationStack`.
    case push
    /// Main window (Home tab or iPad split): route through `model.pendingWorkspace`.
    case pending
    /// Already pushed directly from `WorkspaceScreen`: dismissing returns there.
    case dismiss
}

extension EnvironmentValues {
    /// How a tab's Space pill navigates to its workspace.
    @Entry var workspaceDestination = WorkspaceDestination.push
}

/// The Workspaces tab, laid out like Sheprd's sidebar: every computer
/// with its load, then its repositories, each with its own checkout and
/// its linked worktrees. A computer running more than one Herdr session
/// lists its repositories under each session's name. A workspace opens on
/// a screen of its own with its tabs (`WorkspaceScreen`). Search covers
/// workspaces, chats, their messages, and terminals on every computer,
/// collapsed or not.
///
/// With many computers the list gets long, so each collapses to its header,
/// all of them at once from the toolbar, and a long list gets a section
/// index on its edge, as Contacts has.
struct WorkspacesTab: View {
    @Environment(AppModel.self) private var model
    @Environment(WindowState.self) private var window: WindowState?
    @Environment(\.stackPush) private var stackPush
    /// A phone's tabs put New Workspace under the thumb instead.
    @Environment(\.newWorkspaceInBar) private var newWorkspaceInBar
    @Environment(\.searchInTab) private var searchInTab
    /// Shared with the iPad sidebar's Chats tab, so one search follows
    /// the person across both.
    @Binding var query: String
    /// A workspace opened by tapping a row in the UIKit table, where the
    /// stack takes no routes (the iPad's sidebar).
    @State private var openedWorkspace: WorkspaceKey?
    /// The computer whose page is open from its header menu.
    @State private var details: String?
    @State private var sharingDevice: String?
    @State private var automationDevice: String?
    @State private var forgetting: Computer?
    /// What the table shows, as the toolbar needs it: updated only when a
    /// value changes so live fleet reports never rebuild this view tree.
    @State private var summary = WorkspacesSummary()

    var body: some View {
        Group {
            if query.isEmpty { list } else { SearchResults(query: query) }
        }
        // The rows' pull request badges; the lists have a tab of their own.
        .gitHubRefresh(showsLists: false)
        // A phone searches in its Search tab instead.
        .searchable($query, prompt: "Workspaces, chats, terminals", when: searchInTab)
        // No title, as Home and Settings have none.
        .navigationBarTitleDisplayMode(.inline)
        .navigationDestination(for: WorkspaceKey.self) { WorkspaceScreen(key: $0).makesRoomForConnectionToast() }
        .navigationDestination(item: $openedWorkspace) { WorkspaceScreen(key: $0).makesRoomForConnectionToast().offStackPath() }
        .sheet(isPresented: Binding(get: { sharingDevice != nil }, set: { if !$0 { sharingDevice = nil } })) {
            if let sharingDevice { NavigationStack { HostSharingScreen(device: sharingDevice) } }
        }
        .navigationDestination(item: $automationDevice) { AutomationScreen(device: $0) }
        .navigationDestination(item: $details) { ComputerScreen(device: $0).makesRoomForConnectionToast() }
        .onChange(of: model.pendingComputer, initial: true) { _, device in
            guard let device else { return }
            details = device
            model.pendingComputer = nil
        }
        .forgetConfirmation($forgetting)
        #if DEBUG
        .task { if UserDefaults.standard.bool(forKey: "openComputer") { details = model.computers.first?.device } }
        #endif
        .toolbar {
            if query.isEmpty, summary.showsTagFilter {
                ToolbarItem(placement: .topBarLeading) { TagFilterMenu() }
            }
            if query.isEmpty, summary.machineIDs.count > 1 {
                ToolbarItem(placement: .topBarTrailing) {
                    let shown = summary.machineIDs
                    let folded = model.collapsed.computers.allCollapsed(shown)
                    Button(
                        folded ? "Expand All" : "Collapse All",
                        systemImage: folded ? "rectangle.expand.vertical" : "rectangle.compress.vertical"
                    ) {
                        withAnimation(.snappy) { model.collapsed.computers.toggleAll(shown) }
                    }
                }
            }
            if newWorkspaceInBar {
                ToolbarItem(placement: .topBarTrailing) {
                    Button("New Workspace", systemImage: "plus") { model.creating = .workspace(device: nil) }
                        .disabled(!summary.hasMachines)
                }
            }
            AccountToolbarItem()
        }
    }

    @State private var deployingServer = false
    @State private var installingSsh = false

    private var list: some View {
        WorkspacesTable(
            model: model,
            summary: summary,
            actions: WorkspacesListController.Actions(
                openWorkspace: { key in
                    if let stackPush { stackPush.push(.workspace(key)) } else { openedWorkspace = key }
                },
                openHostSharing: { sharingDevice = $0 },
                openAutomations: { automationDevice = $0 },
                openDetails: { details = $0 },
                forget: { forgetting = $0 },
                pairAgain: { window?.pairing = true },
                openServerDeploy: { deployingServer = true },
                dismissFailedDeploy: { model.serverDeploy.dismissFailedDeploy() },
                openSshInstall: { installingSsh = true },
                dismissFailedSshInstall: { model.sshInstall.dismissFailedInstall() }
            )
        )
        .equatable()
        .ignoresSafeArea()
        .nearbyBanner()
        .overlay {
            if summary.isEmpty {
                ContentUnavailableView {
                    Label("No computers yet", systemImage: "desktopcomputer")
                } description: {
                    Text("Deploy a Sheprd server on DigitalOcean, install on an SSH host, or pair an existing computer from Home.")
                } actions: {
                    VStack(spacing: 10) {
                        Button {
                            deployingServer = true
                        } label: {
                            Label("Deploy a Sheprd Server", systemImage: "bolt.horizontal.circle.fill")
                        }
                        .buttonStyle(.glassProminent)
                        Button {
                            installingSsh = true
                        } label: {
                            Label("Install on an SSH Host", systemImage: "terminal")
                        }
                        .buttonStyle(.glass)
                    }
                }
            }
        }
        .sheet(isPresented: $deployingServer) {
            ServerDeployView()
        }
        .sheet(isPresented: $installingSsh) {
            SshInstallView()
        }
    }
}

/// Workspaces' UIKit list (`WorkspacesListController`) in SwiftUI.
/// `Equatable` keeps SwiftUI from updating the controller on unrelated
/// parent redraws; the controller follows the model itself via `ModelFollower`.
private struct WorkspacesTable: UIViewControllerRepresentable, Equatable {
    let model: AppModel
    let summary: WorkspacesSummary
    let actions: WorkspacesListController.Actions

    nonisolated static func == (lhs: WorkspacesTable, rhs: WorkspacesTable) -> Bool { true }

    func makeUIViewController(context: Context) -> WorkspacesListController {
        let controller = WorkspacesListController(model: model)
        controller.summary = summary
        controller.actions = actions
        controller.loadViewIfNeeded()
        return controller
    }

    func updateUIViewController(_ controller: WorkspacesListController, context: Context) {
        controller.summary = summary
        controller.actions = actions
    }
}

/// Where the phone stands with a computer, after its name.
struct MachineStatus: View {
    var machine: Fleet.Machine

    var body: some View {
        switch machine.presentedStatus {
        case .online:
            HStack(spacing: 6) {
                if let waiting = machine.home?.waiting, waiting > 0 {
                    Text(waiting == 1 ? "1 needs you" : "\(waiting) need you").font(.caption.weight(.semibold)).foregroundStyle(.white)
                        // Squeezed by a long name, the pill broke "need you"
                        // across two lines; the name truncates instead.
                        .fixedSize()
                        .padding(.horizontal, 8).padding(.vertical, 2).background(Home.AgentStatus.blocked.color, in: .capsule)
                }
                Circle().fill(.green).frame(width: 8, height: 8).accessibilityLabel("Connected")
            }
        case .connecting:
            ProgressView().controlSize(.small)
        case .relayBanned:
            Label("Relay ban", systemImage: "nosign").font(.caption).foregroundStyle(.red)
        case .offline:
            Image(systemName: "wifi.slash").foregroundStyle(.secondary).accessibilityLabel("Offline")
        case .revoked:
            Image(systemName: "exclamationmark.triangle").foregroundStyle(.red).accessibilityLabel("Unpaired")
        case .outdated:
            Image(systemName: "arrow.up.circle").foregroundStyle(.orange).accessibilityLabel("Needs a newer Sheprd")
        }
    }
}

/// A share of the computer in use, as Sheprd's host rows draw it.
struct LoadGauge: View {
    var label: String
    var percent: Int
    var barColor: Color? = nil

    var body: some View {
        HStack(spacing: 5) {
            Text(label).font(.caption2.weight(.semibold))
            Capsule().fill(.quaternary).frame(width: 34, height: 5)
                .overlay(alignment: .leading) {
                    Capsule().fill(barColor ?? (percent >= 80 ? .orange : .secondary))
                        .frame(width: 34 * CGFloat(min(max(percent, 0), 100)) / 100, height: 5)
                }
            Text("\(percent)%").font(.caption2.monospacedDigit())
        }
        // The row shares its width with the workspace count: without this
        // the row squeezes these texts until "CPU" breaks across two lines.
        .fixedSize(horizontal: true, vertical: false)
        .foregroundStyle(.secondary)
        .accessibilityElement(children: .ignore)
        .accessibilityLabel("\(label) \(percent) percent")
    }
}

/// A workspace in its repository's section: the checkout's branch, or the
/// worktree's name, its agents, and its pull request.
struct WorkspaceRow: View {
    var workspace: Home.Workspace
    var repositoryLabel: String

    var body: some View {
        HStack(spacing: 10) {
            WorkspaceMark(workspace: workspace)
            VStack(alignment: .leading, spacing: 1) {
                if let branch = ownBranch {
                    Text(branch).font(.body.monospaced()).lineLimit(1).truncationMode(.middle)
                } else {
                    Text(workspace.label).lineLimit(1)
                }
                if let counts { Text(counts).font(.caption).foregroundStyle(.secondary) }
            }
            Spacer(minLength: 4)
            if workspace.uncommitted == true { UncommittedMark() }
            WorkspacePullRequestBadge(workspace: workspace)
        }
    }

    /// A repository's own checkout named after it shows its branch, as the
    /// desktop shows `main` under the repository.
    private var ownBranch: String? {
        guard workspace.worktree?.linked != true, workspace.label == repositoryLabel else { return nil }
        return workspace.branch
    }

    private var counts: String? {
        let agents = workspace.chats.count + workspace.terminals.filter { $0.agent != nil }.count
        guard agents > 0 else { return nil }
        let shells = workspace.terminals.filter { $0.agent == nil }.count
        let text = agents == 1 ? "1 agent" : "\(agents) agents"
        return switch shells {
        case 0: text
        case 1: "\(text) · 1 terminal"
        default: "\(text) · \(shells) terminals"
        }
    }
}

/// What a workspace's row says of its pull request: the one it has, or that
/// its commits still need one.
struct WorkspacePullRequestBadge: View {
    var workspace: Home.Workspace

    /// Whether this workspace has a pull request or unopened-commits badge to draw.
    @MainActor
    static func shows(for workspace: Home.Workspace) -> Bool {
        GitHubDirect.shared.badge(for: workspace) != nil || workspace.unopenedCommits != nil
    }

    var body: some View {
        // GitHub's own answer when the phone read it, else the computer's.
        if let pullRequest = GitHubDirect.shared.badge(for: workspace) {
            PullRequestPill(pullRequest: pullRequest)
        } else if let commits = workspace.unopenedCommits {
            UnopenedPill(commits: commits)
        }
    }
}
