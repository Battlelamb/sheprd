import SheprdGitHub
import SheprdRemoteCore
import SwiftUI

/// The pull requests the github.com account wrote, and those asking for its
/// review, on any repository, including ones no computer has a workspace
/// for. Each says where its branch is checked out. Review requests come
/// first while there are any: they wait on the person.
///
/// The Pull Requests tab, beside Workspaces: it reads the lists while it is
/// in front, as the Workspaces tab reads its badges.
struct PullRequestsList: View {
    @Environment(AppModel.self) private var model
    @Environment(\.openURL) private var openURL
    @Environment(\.stackPush) private var stackPush
    @Environment(\.valuePush) private var valuePush
    var section: Binding<GitHubTabSection>? = nil
    /// A workspace opened from a row's menu.
    @State private var opened: WorkspaceKey?
    /// A pull request opened by tapping a row in the UIKit table.
    @State private var openedPullRequest: PullRequestRoute?
    /// Words a pull request's title, repository, number, author, or branch
    /// must hold to be listed.
    @State private var query = ""
    @AppStorage(PullRequestSort.key) private var sort = PullRequestSort.updated
    @AppStorage(PullRequestFilter.key) private var filter = PullRequestFilter()

    private var direct: GitHubDirect { GitHubDirect.shared }

    var body: some View {
        PullRequestsTable(
            model: model,
            config: .init(query: query, sort: sort, filter: filter),
            actions: PullRequestsTableController.Actions(
                openPullRequest: { if let valuePush { valuePush.push($0) } else { openedPullRequest = $0 } },
                // On the path, so the tabs it opens stack above it.
                openWorkspace: { key in
                    if let stackPush { stackPush.push(.workspace(key)) } else { opened = key }
                },
                openURL: { openURL($0) },
                refresh: { await direct.refreshLists(source: model.fleet.gitHubLenders, states: filter.states) }
            )
        )
        .equatable()
        .ignoresSafeArea()
        .overlay { empty }
        .searchable(text: $query, placement: .navigationBarDrawer(displayMode: .always), prompt: "Title, repository, author, branch")
        // No title, as Home and Workspaces have none; the search heads it.
        .navigationBarTitleDisplayMode(.inline)
        #if DEBUG
        .task { if let text = UserDefaults.standard.string(forKey: "pullRequestSearch") { query = text } }
        #endif
        .toolbar {
            ToolbarItem(placement: .topBarLeading) { PullRequestSortMenu(sort: $sort) }
            if let section {
                ToolbarItem(placement: .principal) { GitHubSectionPicker(selection: section) }
                ToolbarItem(placement: .topBarTrailing) {
                    PullRequestFilterMenu()
                }
            } else {
                ToolbarItem(placement: .topBarLeading) {
                    PullRequestFilterMenu()
                }
            }
            AccountToolbarItem()
        }
        .gitHubRefresh(showsLists: true)
        .navigationDestination(for: PullRequestRoute.self) { route in
            PullRequestDetailScreen(route: route, title: direct.title(for: route))
                .makesRoomForConnectionToast()
        }
        .navigationDestination(item: $openedPullRequest) { route in
            PullRequestDetailScreen(route: route, title: direct.title(for: route))
                .makesRoomForConnectionToast()
        }
        .navigationDestination(item: $opened) { WorkspaceScreen(key: $0).makesRoomForConnectionToast().offStackPath() }
    }

    @ViewBuilder private var empty: some View {
        if let lists = direct.lists.lists, lists.filtered(filter).isEmpty, lists.states != filter.states, direct.loadingLists {
            // Read for other states, as just after the filter changed. Even
            // a read of more states says little: its 50 open pull requests
            // may hold none of the older drafts a narrower read finds.
            LoadingPullRequests()
        } else if let lists = direct.lists.lists, lists.filtered(filter).isEmpty, !lists.isEmpty || !filter.isStandard {
            unmatched
        } else if let lists = direct.lists.lists?.filtered(filter), !lists.isEmpty, lists.matching(query).isEmpty {
            ContentUnavailableView.search(text: query)
        } else if direct.loadingLists, direct.lists.lists == nil {
            // Rather than what an earlier read said, while a new one runs.
            LoadingPullRequests()
        } else {
            unloaded
        }
    }

    /// Nothing the filter lists, of what was read for it.
    private var unmatched: some View {
        ContentUnavailableView {
            Label("No pull requests", systemImage: "line.3.horizontal.decrease.circle")
        } description: {
            Text("None match the filter.")
        } actions: {
            Button("Show Open Pull Requests") { withAnimation(.snappy) { filter = PullRequestFilter() } }
                .buttonStyle(.bordered)
        }
    }

    @ViewBuilder private var unloaded: some View {
        switch direct.lists {
        case .noAccount:
            ContentUnavailableView {
                Label("No GitHub account", systemImage: "arrow.triangle.pull")
            } description: {
                Text("Sign in to GitHub on this \(UIDevice.current.model), or let a paired computer lend its sign-in.")
            } actions: {
                NavigationLink("Open Settings › GitHub") { GitHubSettingsView().makesRoomForConnectionToast() }
                    .buttonStyle(.borderedProminent)
            }
        case .unread:
            LoadingPullRequests()
        case let .read(lists) where lists.isEmpty:
            ContentUnavailableView("No open pull requests", systemImage: "arrow.triangle.pull",
                                   description: Text("Pull requests you opened, and those asking for your review, appear here."))
        case .failed(nil):
            ContentUnavailableView("GitHub could not be read", systemImage: "exclamationmark.triangle",
                                   description: Text("Pull down to try again."))
        case .read, .failed:
            EmptyView()
        }
    }
}

/// The order of the Pull Requests tab, at its top left as Home's is.
private struct PullRequestSortMenu: View {
    @Binding var sort: PullRequestSort

    var body: some View {
        Menu {
            Picker("Sort Pull Requests", selection: $sort.animation()) {
                ForEach(PullRequestSort.allCases) { sort in
                    switch sort {
                    case .updated: Label("Recently Updated", systemImage: "clock").tag(sort)
                    case .status: Label("Status", systemImage: "exclamationmark.circle").tag(sort)
                    }
                }
            }
        } label: {
            Image(systemName: "arrow.up.arrow.down")
        }
        .accessibilityLabel("Sort pull requests")
    }
}

/// A spinner saying the lists are being read from GitHub.
private struct LoadingPullRequests: View {
    var body: some View {
        HStack(spacing: 8) {
            ProgressView()
            Text("Loading pull requests…").foregroundStyle(.secondary)
        }
        .frame(maxWidth: .infinity)
    }
}

/// Pull Requests' UIKit table in SwiftUI.
private struct PullRequestsTable: UIViewControllerRepresentable, Equatable {
    let model: AppModel
    let config: PullRequestsTableController.Config
    let actions: PullRequestsTableController.Actions

    nonisolated static func == (lhs: PullRequestsTable, rhs: PullRequestsTable) -> Bool {
        lhs.config == rhs.config
    }

    func makeUIViewController(context: Context) -> PullRequestsTableController {
        let controller = PullRequestsTableController(model: model)
        controller.actions = actions
        controller.configure(config)
        controller.loadViewIfNeeded()
        return controller
    }

    func updateUIViewController(_ controller: PullRequestsTableController, context: Context) {
        controller.actions = actions
        controller.configure(config)
    }
}

/// An icon and its text side by side. A `Label` in a list row takes the
/// row's icon column, which spreads these small captions apart.
struct IconText: View {
    var title: String
    var systemImage: String

    init(_ title: String, systemImage: String) {
        self.title = title
        self.systemImage = systemImage
    }

    var body: some View {
        HStack(spacing: 4) {
            Image(systemName: systemImage)
            Text(verbatim: title)
        }
    }
}
