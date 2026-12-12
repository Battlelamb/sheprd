import SheprdRemoteCore
import SwiftUI

/// A row of an agent list: a chat, or an agent in a terminal tab.
enum HomeRow: Identifiable, Equatable {
    case chat(ChatItem)
    case agent(TerminalItem)

    /// Where the person's choice of order is kept.
    static let sortKey = "agentSort"

    var id: String {
        switch self {
        case let .chat(item): "chat/\(item.id)"
        case let .agent(item): "agent/\(item.id)"
        }
    }

    /// `chats` and `agents` together, in `sort`'s order.
    static func sections(_ sort: AgentSort, chats: [ChatItem], agents: [TerminalItem]) -> [AgentSort.Section<HomeRow>] {
        sort.sections(of: chats.map(HomeRow.chat) + agents.map(HomeRow.agent), facts: \.facts)
    }

    /// The status its row is listed by, which the edge index colors it in.
    var status: Home.AgentStatus { facts.status }

    /// Starred on some device, so it lists under Favorites, away from its
    /// workspace's section.
    var favorite: Bool { facts.favorite }

    private var facts: AgentSort.Facts {
        switch self {
        case let .chat(item):
            // An answered question is on its way, so it no longer waits.
            let status: Home.AgentStatus = item.needsYou ? .blocked
                : item.working || item.chat.status == .blocked ? .working : item.chat.status
            // Set only during a turn, which a question does not end.
            let started = item.chat.summary?.turnStartedMs.map { Date(timeIntervalSince1970: Double($0) / 1000) }
            return AgentSort.Facts(
                status: status,
                date: [started, item.lastAnswer].compactMap { $0 }.max(),
                title: item.chat.title,
                group: "\(item.computer.device)/\(item.workspace.id)",
                groupTitle: "\(item.workspace.label) · \(item.computer.name)",
                favorite: item.chat.favorite == true
            )
        case let .agent(item):
            return AgentSort.Facts(
                status: item.agent?.status ?? .unknown,
                date: item.changed,
                title: item.title,
                group: "\(item.computer.device)/\(item.workspace.id)",
                groupTitle: "\(item.workspace.label) · \(item.computer.name)",
                favorite: item.agent?.favorite == true
            )
        }
    }
}

extension AgentSort.Section where Item == HomeRow {
    /// Count hosts after filtering and separating Favorites, even when folded.
    var recentCounts: String? {
        guard id == AgentSort.recent.rawValue else { return nil }
        let hosts = Set(items.lazy.map { row -> String in
            switch row {
            case let .chat(item): item.computer.device
            case let .agent(item): item.computer.device
            }
        })
        guard hosts.count > 1 else { return nil }
        return String(localized: "\(items.count.formatted()) on \(hosts.count.formatted()) hosts")
    }
}

/// Chooses how the agent lists are ordered, as the desktop's agent panel
/// does.
struct AgentSortMenu: View {
    @Binding var sort: AgentSort
    /// Folding every section, when the list has several.
    var folding: Folding?

    struct Folding {
        var folded: Bool
        var toggle: () -> Void
    }

    var body: some View {
        Menu {
            Picker("Sort Agents", selection: $sort.animation()) {
                ForEach(AgentSort.allCases) { sort in
                    switch sort {
                    case .priority: Label("Priority", systemImage: "exclamationmark.circle").tag(sort)
                    case .recent: Label("Recent", systemImage: "clock").tag(sort)
                    case .workspace: Label("Workspace", systemImage: "square.stack.3d.up").tag(sort)
                    }
                }
            }
            if let folding {
                Section {
                    Button(
                        folding.folded ? "Expand All" : "Collapse All",
                        systemImage: folding.folded ? "rectangle.expand.vertical" : "rectangle.compress.vertical",
                        action: folding.toggle
                    )
                }
            }
        } label: {
            Image(systemName: "arrow.up.arrow.down")
        }
        .accessibilityLabel("Sort agents")
    }
}
