#if DEBUG
import SheprdRemoteCore
import SwiftUI

/// The demo's computers and chats (`DemoData`), for catalog rows and cards.
@MainActor
enum CatalogSamples {
    static let chats: [ChatItem] = DemoData.computers.flatMap { computer in
        (DemoData.home(of: computer.device)?.workspaces ?? []).flatMap { workspace in
            workspace.chats.enumerated().map { index, chat in
                ChatItem(computer: computer, workspace: workspace, chat: chat,
                         lastAnswer: .now.addingTimeInterval(-Double(index + 1) * 7 * 60))
            }
        }
    }

    /// A chat with a question waiting, for the needs-you card.
    static var asking: (item: ChatItem, question: Permission)? {
        chats.lazy.compactMap { item in item.question.map { (item: item, question: $0) } }.first
    }

    static func chats(_ status: Home.AgentStatus) -> [ChatItem] {
        chats.filter { $0.chat.status == status && $0.question == nil }
    }

    static let pullRequests: [Home.PullRequest] = [Home.PullRequest.Tone.attention, .held, .waiting, .queued, .ready, .merged, .other]
        .enumerated().map { Home.PullRequest(number: UInt64(400 + $0.offset), url: "https://github.com", tone: $0.element) }

    /// The demo's Library, for its tiles, cards, and rows.
    static func library(_ kind: LibraryKind) -> [LibraryEntry] {
        DemoData.library(LibraryQuery(kind: kind)).items.map { LibraryEntry(item: $0, sources: [DemoData.studio.device]) }
    }
}

/// Agent icons, status marks, pills, and tiles in every state.
struct CatalogIdentity: View {
    private static let statuses: [Home.AgentStatus] = [.blocked, .working, .done, .idle, .unknown]

    var body: some View {
        CatalogPageScroll {
            CatalogSection(title: "Agent icon", note: "Small 20 inline, medium 28 in rows, large 40 in headers. The badge shows only when it needs you, works, or finished.") {
                HStack(spacing: Tokens.Space.xxl) {
                    ForEach(Self.statuses, id: \.self) { status in
                        AgentIcon(agent: "claude", status: status)
                    }
                }
                HStack(alignment: .bottom, spacing: Tokens.Space.xxl) {
                    AgentIcon(agent: "codex", size: Tokens.Size.agentIconSmall)
                    AgentIcon(agent: "codex", size: Tokens.Size.agentIconMedium)
                    AgentIcon(agent: "codex", size: Tokens.Size.agentIconLarge, status: .done)
                    AgentIcon(agent: "someone-new", size: Tokens.Size.agentIconLarge)
                }
                .padding(.top, Tokens.Space.s)
            }
            CatalogSection(title: "Status marks", note: "Workspace marks at 10; section headers draw them larger.") {
                HStack(spacing: Tokens.Space.xxl) {
                    ForEach(Self.statuses, id: \.self) { status in
                        VStack(spacing: Tokens.Space.s) {
                            StatusMark(status: status)
                            StatusMark(status: status, size: Tokens.Icon.lg)
                            Text(status.label).font(.caption2).foregroundStyle(.secondary)
                        }
                    }
                }
            }
            CatalogSection(title: "Status rail", note: "Dashed while only background work goes on. Differentiate Without Color swaps the capsule for its glyph.") {
                HStack(spacing: Tokens.Space.xxxl) {
                    ForEach([Home.AgentStatus.blocked, .working, .done], id: \.self) { status in
                        HStack(spacing: Tokens.Space.m) {
                            StatusRail(status: status).frame(height: 36)
                            StatusRail(status: status, glyph: true)
                        }
                    }
                    HStack(spacing: Tokens.Space.m) {
                        StatusRail(status: .working, dashed: true).frame(height: 36)
                        StatusRail(status: .working, dashed: true, glyph: true)
                    }
                }
            }
            CatalogStatusLine()
            CatalogSection(title: "Pills") {
                EditableLabelPill(name: "Review", rename: {}, remove: {})
                PillFlow {
                    TagPill(tag: "ios")
                    TagPill(tag: "urgent")
                    TagPill(tag: "relay", selected: true, symbol: "checkmark")
                    Pill(text: "2 need you", color: Home.AgentStatus.blocked.color)
                    Pill(text: "Demo", color: .accentColor, look: .filled)
                    Pill(text: "+PR (3)", look: .neutral)
                    UnopenedPill(commits: 3)
                    UncommittedMark()
                }
                PillFlow {
                    ForEach(CatalogSamples.pullRequests, id: \.number) { PullRequestPill(pullRequest: $0) }
                }
            }
            CatalogSection(title: "Tiles") {
                HStack(spacing: Tokens.Space.l) {
                    RepositoryAvatar(label: "sheprd")
                    RepositoryAvatar(label: "moonframe", size: Tokens.Size.agentIconMedium)
                    RepositoryAvatar(label: "herdr", size: Tokens.Size.agentIconLarge)
                    SettingsIcon(symbol: "desktopcomputer", color: .blue)
                    SettingsIcon(symbol: "bell.badge.fill", color: .red)
                    SettingsIcon(symbol: "antenna.radiowaves.left.and.right", color: .teal)
                }
            }
        }
    }
}

/// Agent rows, section headers, settings rows, and row actions in lists.
struct CatalogLists: View {
    @State private var folded = false
    @State private var notifications = true
    @State private var appearance = "System"

    private static let index = [
        indexPart("Needs you", .blocked, 1), indexPart("Working", .working, 4), indexPart("Idle", .idle, 9),
    ]

    private static func indexPart(_ title: String, _ status: Home.AgentStatus, _ count: Int) -> EdgeIndex.Part {
        EdgeIndex.Part(target: title, title: title, rows: (0..<count).map { (id: "\(title)/\($0)", status: status) })
    }

    var body: some View {
        List {
            Section {
                ForEach(Array(CatalogSamples.chats.prefix(5))) { item in
                    WorkspaceRowLabel(unread: item.unread) { ChatRowLabel(item: item) }
                        .swipeActions(edge: .leading) {
                            Button("Read", systemImage: "envelope.open.fill") {}.tint(.gray)
                            Button("Favorite", systemImage: "star.fill") {}.tint(.yellow)
                            Button("Summarize", systemImage: "sparkles") {}.tint(.indigo)
                        }
                        .swipeActions(edge: .trailing) {
                            Button("Close", systemImage: "xmark", role: .destructive) {}
                        }
                        .contextMenu {
                            Button("Mark as Read", systemImage: "envelope.open") {}
                            Button("Add to Favorites", systemImage: "star") {}
                            Button("Close Chat", systemImage: "xmark", role: .destructive) {}
                        }
                }
            } header: {
                Text("Agent rows")
            } footer: {
                Text("Swipe right to read, star, or summarize; left to close. Every action is also in the long-press menu.")
            }
            Section("Chat rows by standing") {
                ForEach(CatalogSamples.standings) { item in
                    WorkspaceRowLabel(unread: item.unread) { ChatRowLabel(item: item) }
                }
                    // Where Sign in would open the chat.
                    .environment(\.stackPush, StackPush { _ in })
            }
            Section("Section headers") {
                // Stacked on the list's background, as Home draws them
                // above their rows, not as cells of their own.
                VStack(alignment: .leading, spacing: 0) {
                    SectionHeader(title: "Needs you", mark: .status(.blocked), count: 2, folded: folded) { folded.toggle() }
                    SectionHeader(title: "Working", mark: .status(.working), count: 5, folded: false)
                    SectionHeader(title: "Idle", mark: .status(.idle), count: 9, folded: true)
                    SectionHeader(title: "Favorites", mark: .symbol("star.fill", .yellow), count: 3, folded: false)
                    SectionHeader(title: "Not foldable", count: 1)
                }
                .listRowInsets(EdgeInsets(top: 0, leading: Tokens.Space.xs, bottom: 0, trailing: Tokens.Space.xs))
                .listRowBackground(Color.clear)
            }
            Section {
                HStack(spacing: Tokens.Space.l) {
                    LibraryTile(kind: .media, count: 612) {}
                    LibraryTile(kind: .link) {}
                }
                .listRowInsets(EdgeInsets())
                .listRowBackground(Color.clear)
                HStack(alignment: .top, spacing: Tokens.Space.l) {
                    ForEach(CatalogSamples.library(.media).prefix(2)) { LibraryCard(entry: $0) }
                }
                ForEach(LibraryKind.allCases) { kind in
                    ForEach(CatalogSamples.library(kind).suffix(1)) { LibraryRow(entry: $0) }
                }
            } header: {
                Text("Library")
            } footer: {
                Text("Kind tiles, with a count when it is known; a card in grids and strips; a row in lists. A purged file keeps its preview.")
            }
            Section {
                HStack {
                    Spacer()
                    EdgeIndexStrip(parts: Self.index) { _ in }
                }
                .frame(height: 200)
            } header: {
                Text("Edge index")
            } footer: {
                Text("Lists of 12 or more agents. A touch or a drag along it scrolls there.")
            }
            Section {
                NavigationLink {} label: {
                    LabeledContent {
                        Text("2 online")
                    } label: {
                        Label { Text("Computers") } icon: { SettingsIcon(symbol: "desktopcomputer", color: .blue) }
                    }
                }
                NavigationLink {} label: {
                    Label { Text("Relays") } icon: { SettingsIcon(symbol: "antenna.radiowaves.left.and.right", color: .teal) }
                }
                Toggle(isOn: $notifications) {
                    Label { Text("Notifications") } icon: { SettingsIcon(symbol: "bell.badge.fill", color: .red) }
                }
                LabeledContent("Version", value: "1.0 (42)")
            } header: {
                Text("Settings rows")
            } footer: {
                Text("Footnotes sit under a group in secondary text.")
            }
            Section("Choice") {
                ForEach(["System", "Light", "Dark"], id: \.self) { choice in
                    Button {
                        appearance = choice
                    } label: {
                        HStack {
                            Text(choice).foregroundStyle(.primary)
                            Spacer()
                            if appearance == choice { Image(systemName: "checkmark").foregroundStyle(.tint).fontWeight(.semibold) }
                        }
                    }
                }
            }
        }
        .listStyle(.insetGrouped)
    }
}
#endif
