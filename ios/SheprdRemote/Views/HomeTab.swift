import SheprdRemoteCore
import SwiftUI

/// Home B: every agent in the order the person chose, a question answered
/// in place. A phone searches in its Search tab (`SearchTab`).
struct HomeTab: View {
    @Environment(AppModel.self) private var model
    @Environment(WindowState.self) private var window: WindowState?
    @AppStorage(HomeRow.sortKey) private var sort = AgentSort.priority
    @Binding var pairing: Bool
    /// Lists only agents with a reply no one read.
    @AppStorage("homeUnreadOnly") private var unreadOnly = false
    /// What the list shows, as the toolbar needs it, changed only when it
    /// does: reading the model here would update this view, and every view
    /// in the window with it, on each of the computers' reports.
    @State private var summary = HomeSummary()
    @State private var inbox: InboxSheet?

    var body: some View {
        let unread = summary.unread
        chats
        .safeAreaInset(edge: .top, spacing: 0) { ActiveAgentLabel() }
        .navigationBarTitleDisplayMode(.inline)
        .sheet(item: $inbox) { InboxList(request: $0, sort: sort, unreadOnly: unreadOnly) }
        .onAppear { window?.home = true }
        .onDisappear { window?.home = false }
        .toolbar { if model.hasComputers { toolbar(summary.sectionKeys, unread: unread) } }
    }

    @ToolbarContentBuilder
    private func toolbar(_ shown: [String], unread: [PaneKey]) -> some ToolbarContent {
        // Folding every section is in the sort menu, so the bar keeps room
        // for the avatar even at large text sizes.
        ToolbarItem(placement: .topBarLeading) {
            AgentSortMenu(sort: $sort, folding: shown.count > 1 ? AgentSortMenu.Folding(
                folded: model.collapsed.home.allCollapsed(shown),
                toggle: { withAnimation(.snappy) { model.collapsed.home.toggleAll(shown) } }
            ) : nil)
        }
        ToolbarItem(placement: .topBarLeading) { AgentFilterMenu(inbox: { inbox = InboxSheet(folder: $0) }) }
        if !unread.isEmpty || unreadOnly {
            ToolbarItem(placement: .topBarLeading) {
                UnreadMenu(unread: unread, only: $unreadOnly)
            }
        }
        ToolbarItem(placement: .topBarTrailing) {
            Button("Talk to Sheprd", systemImage: "waveform") { model.talk() }
                .disabled(!summary.hasMachines)
        }
        // New Workspace comes from `RootView`.
        AccountToolbarItem()
    }

    /// Home's sections in `sort`'s order, with the unread agents' panes
    /// among them, which the toolbar counts.
    static func sections(_ model: AppModel, sort: AgentSort, unreadOnly: Bool) -> ([AgentSort.Section<HomeRow>], [PaneKey]) {
        let listed = model.agentListFilter()
        let chats = model.fleet.chatItems.filter {
            listed($0.computer, $0.workspace, $0.chat.labels) && $0.inboxFolder == .active
        }
        // A terminal with nothing to open contributes neither a row nor a host.
        let agents = model.fleet.agentTerminals.filter {
            listed($0.computer, $0.workspace, $0.agent?.labels) && $0.route != nil
        }
        let unread = (chats.map(HomeRow.chat) + agents.map(HomeRow.agent))
            .compactMap(\.readTarget).filter(\.unread).map(\.key)
        let sections = HomeRow.sections(
            sort,
            chats: unreadOnly ? chats.filter(\.unread) : chats,
            agents: unreadOnly ? agents.filter(\.unread) : agents
        )
        return (sections, unread)
    }

    private var chats: some View {
        let model = model
        let sort = sort
        let unreadOnly = unreadOnly
        // The list reads the sections itself as the model changes, not
        // through this view (`HomeListController`).
        return ChatList(
            feed: HomeListFeed(sort: sort, summary: summary) { Self.sections(model, sort: sort, unreadOnly: unreadOnly) },
            shows: "\(sort.rawValue)/\(unreadOnly)",
            selectChat: { inbox = InboxSheet(folder: .active, first: $0) }
        )
        .equatable()
            .nearbyBanner()
            .fleetOffer()
            .demoOffer(pairing: $pairing)
            .overlay {
                // Unpaired computers' cards fill Home instead.
                if let label = model.agentScopeStore.label, summary.sectionKeys.isEmpty {
                    ContentUnavailableView("No matching agents", systemImage: "tag",
                                           description: Text("No agents in this list have the label “\(label)”."))
                } else if model.agentScopeStore.onlineOnly, model.hasComputers, summary.sectionKeys.isEmpty {
                    ContentUnavailableView("No matching agents", systemImage: "line.3.horizontal.decrease.circle",
                                           description: Text("Turn off Online Computers Only in Filter agents to include offline computers."))
                } else if !model.shownComputers.isEmpty, summary.listsNothing {
                    ContentUnavailableView("No chats", systemImage: "bubble.left.and.text.bubble.right",
                                           description: Text("Chats and agents running in Sheprd on your computers appear here."))
                }
            }
    }
}
