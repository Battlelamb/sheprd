import SheprdFleetLog
import SheprdRemoteCore
import SwiftUI

/// What Home's list shows, as its toolbar and empty state need it. The
/// list sets each value only when it changes, so the views reading them
/// update only then (`HomeListController.refresh`).
@MainActor
@Observable
final class HomeSummary {
    /// The unread agents' panes, which the toolbar counts.
    private(set) var unread: [PaneKey] = []
    /// The sections' `ChatList.key`s, which Collapse All folds.
    private(set) var sectionKeys: [String] = []
    /// No computer runs a chat or an agent, and none unpaired this phone.
    private(set) var listsNothing = false
    /// Some computer is listed, so new work has somewhere to go.
    private(set) var hasMachines = false

    func update(unread: [PaneKey], sectionKeys: [String], listsNothing: Bool, hasMachines: Bool) {
        if self.unread != unread { self.unread = unread }
        if self.sectionKeys != sectionKeys { self.sectionKeys = sectionKeys }
        if self.listsNothing != listsNothing { self.listsNothing = listsNothing }
        if self.hasMachines != hasMachines { self.hasMachines = hasMachines }
    }
}

/// A section of Home's list as its header and its rows' order show it.
struct HomeListSection: Equatable {
    /// `ChatList.key`: what `CollapsedStore.home` keeps it folded by.
    var key: String
    var title: String
    var count: Int
    var recentCounts: String?
    var countLabel: String { recentCounts ?? count.formatted() }
    /// The status its rows share, shown as a colored dot.
    var status: Home.AgentStatus?
    /// The favorites' section, which shows a star instead.
    var starred = false
    var folded = false
    /// Its rows' ids, none while folded.
    var rows: [String]
}

/// What Home's list shows: the maintainer's announcement first, the cards
/// of computers that unpaired this phone, its sections, and each row's
/// content.
@MainActor
struct HomeListState {
    var announcement: Announcement.Message?
    var sections: [HomeListSection] = []
    var unpaired: [Computer] = []
    var contents: [String: HomeRowContent] = [:]

    /// The id of the cards' section, which no sort's section has.
    static let unpairedSection = "unpaired"
    /// The announcement's section, above every other.
    static let announcementSection = "announcement"

    static func unpairedID(_ computer: Computer) -> String { "unpaired/\(computer.device)" }

    static func announcementID(_ message: Announcement.Message) -> String { "announcement/\(message.id)" }

    /// What changes when a row moves, appears, or goes, or a header
    /// changes, but not when a row's text does.
    struct Arrangement: Equatable {
        var announcement: Announcement.Message?
        var sections: [HomeListSection]
        var unpaired: [String]
    }

    var arrangement: Arrangement {
        Arrangement(announcement: announcement, sections: sections, unpaired: unpaired.map(Self.unpairedID))
    }

    /// The rows drawn without a separator under them: the last of each
    /// section, and those a card follows, as the card draws its own edge.
    var unseparated: Set<String> {
        var ids = Set<String>()
        for section in sections {
            for (index, id) in section.rows.enumerated() {
                let next = index + 1 < section.rows.count ? section.rows[index + 1] : nil
                if next.map({ contents[$0]?.card != nil }) ?? true { ids.insert(id) }
            }
        }
        return ids
    }
}

/// Makes Home's list state from its sections, keeping each row's content
/// while its agent, place, and pull request stay as they were, so an
/// update from a computer, several a second while agents work, rebuilds
/// only the rows it changed.
@MainActor
final class HomeListBuilder {
    private struct Entry {
        var row: HomeRow
        var grouped: Bool
        var showsComputer: Bool
        var pullRequest: Home.PullRequest?
        /// The minute it was made in: times such as "5m" age.
        var minute: Int
        var content: HomeRowContent
    }

    private var entries: [String: Entry] = [:]
    private var generation: UInt64?
    var luau: LuauAgents? {
        didSet { entries.removeAll(keepingCapacity: true) }
    }

    func state(
        _ sections: [AgentSort.Section<HomeRow>], sort: AgentSort, folded: (String) -> Bool,
        showsComputer: Bool, unpaired: [Computer], announcement: Announcement.Message? = nil, now: Date,
        pullRequest: (Home.Workspace) -> Home.PullRequest?
    ) -> HomeListState {
        // Read even when every row is cached so the controller observes
        // initial preparation, live edits and fallback after a failed edit.
        let current = luau?.preparation.generation
        if generation != current {
            entries.removeAll(keepingCapacity: true)
            generation = current
        }
        let minute = Int(now.timeIntervalSince1970 / 60)
        var state = HomeListState(announcement: announcement, unpaired: unpaired)
        var kept: [String: Entry] = [:]
        for section in sections {
            let key = ChatList.key(section, sort: sort)
            let isFolded = folded(key)
            var rows: [String] = []
            if !isFolded {
                for row in section.items {
                    let grouped = sort == .workspace && !row.favorite
                    let pull = pullRequest(row.workspace)
                    let entry: Entry
                    if let old = entries[row.id], old.minute == minute, old.grouped == grouped, old.showsComputer == showsComputer,
                       old.pullRequest == pull, old.row == row {
                        entry = old
                    } else {
                        let content = HomeRowContent.make(row, grouped: grouped, showsComputer: showsComputer, pullRequest: pull, now: now, luau: luau)
                        entry = Entry(row: row, grouped: grouped, showsComputer: showsComputer, pullRequest: pull, minute: minute, content: content)
                    }
                    kept[row.id] = entry
                    state.contents[row.id] = entry.content
                    rows.append(row.id)
                }
            }
            var header = HomeListSection(
                key: key, title: section.title, count: section.items.count, recentCounts: section.recentCounts, status: section.status,
                starred: section.id == AgentSort.favoritesID, folded: isFolded, rows: rows
            )
            luau?.header(&header)
            state.sections.append(header)
        }
        entries = kept
        return state
    }
}

extension HomeRow {
    /// The workspace the agent runs in.
    var workspace: Home.Workspace {
        switch self {
        case let .chat(item): item.workspace
        case let .agent(item): item.workspace
        }
    }
}
