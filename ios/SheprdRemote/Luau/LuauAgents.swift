import Foundation
import MoonKit
import Observation

/// Compile four row variants instead of one tree per agent. Bind inside
/// HomeListBuilder's cache miss, before native layout and artwork caching.
@MainActor
final class LuauAgents {
    /// One plan for every window on the same model. Only the generation
    /// participates in Home's observation, never the per-row counters.
    @MainActor @Observable
    final class Preparation {
        fileprivate let template: MoonTemplate<Layout>
        private let startup: Task<Void, Never>
        private(set) var generation: UInt64 = 0
        var ready: Bool { template.layout != nil }

        init(cache: URL? = URL.cachesDirectory.appending(path: "agents.moonplan")) {
            let source = Bundle.main.bundleURL.appending(path: "Luau/agents/main.luau")
            let template = MoonTemplate<Layout>(source: source, cache: cache)
            self.template = template
            #if DEBUG
            let file = LuauLive.overlay("agents").appending(path: "main.luau")
            let read = Task.detached(priority: .userInitiated) { try? String(contentsOf: file, encoding: .utf8) }
            startup = Task {
                let overlay = await read.value
                guard !Task.isCancelled else { return }
                if let overlay { await template.reload(overlay: overlay) }
                else { await template.prepare() }
            }
            #else
            template.prefetch()
            startup = Task { await template.prepare() }
            #endif
            template.onChange = { [weak self] in
                guard let self else { return }
                self.generation = self.template.generation
            }
        }

        func prepare() async { await startup.value }

        #if DEBUG
        func reload(overlay: String?) async -> String? {
            // A push can arrive before the saved debug overlay has loaded.
            startup.cancel()
            await template.reload(overlay: overlay)
            return template.problem
        }
        #endif
    }

    let preparation: Preparation
    private var template: MoonTemplate<Layout> { preparation.template }
    private(set) var rowsDrawn = 0
    var failures: Int { template.problem == nil ? 0 : 1 }
    var cacheHit: Bool { template.origin == .cached }

    init(preparation: Preparation = Preparation()) {
        self.preparation = preparation
        #if DEBUG
        LuauLive.shared.agents = self
        #endif
    }

    func header(_ section: inout HomeListSection) {
        guard let layout = template.layout else { return }
        section.title = layout.title.bind(section.title)
        if !layout.count.isIdentity { section.recentCounts = layout.count.bind(section.countLabel) }
    }

    func bind(_ face: inout HomeRowContent.Face, terminal: Bool) {
        guard let layout = template.layout else { return }
        let row = terminal
            ? (face.unread ? layout.terminalUnread : layout.terminal)
            : (face.unread ? layout.chatUnread : layout.chat)
        face.title = row.title.bind(face.title)
        face.detail = row.detail.bind(face.detail)
        face.detailPrimary = row.primary
        face.boldTitle = row.bold == face.unread ? nil : row.bold
        if row.icon != "{symbol}" { face.symbol = row.icon }
        if !row.pull { face.pill = nil }
        if !row.labels { face.tags = [] }
        if !row.workspace { face.place = [] }
        if !row.host, face.place.count == 2 { face.place.removeLast() }
        rowsDrawn += 1
    }

    fileprivate nonisolated struct Layout: MoonLayout {
        static let schema = "org.sheprd.agents.v1"
        let title, count: MoonText
        let chat, chatUnread, terminal, terminalUnread: Row

        init?(template root: Node) {
            guard root.kind == .list, let section = root.children.first, section.kind == .section,
                  let header = section.elements("header").first, header.children.count == 2,
                  let title = header.children.first?.text, let count = header.children.last?.text,
                  let chat = Row(section, key: "chat-read"), let chatUnread = Row(section, key: "chat-unread"),
                  let terminal = Row(section, key: "terminal-read"), let terminalUnread = Row(section, key: "terminal-unread")
            else { return nil }
            self.title = MoonText(title, slot: "title")
            self.count = MoonText(count, slot: "count")
            self.chat = chat
            self.chatUnread = chatUnread
            self.terminal = terminal
            self.terminalUnread = terminalUnread
        }
    }

    fileprivate nonisolated struct Row: Codable, Sendable {
        let title, detail: MoonText
        let icon: String?
        let bold, primary, workspace, host, pull, labels: Bool

        init?(_ section: Node, key: String) {
            guard let link = section.children.first(where: { $0.string("key") == key }),
                  link.kind == .link, link.props["route"]?["agent"]?.string == "{id}",
                  let title = link.children.first(where: { $0.string("key") == "title" }), let text = title.text,
                  let preview = link.children.first(where: { $0.string("key") == "preview" }),
                  let detail = preview.children.first(where: { $0.kind == .text }), let body = detail.text,
                  let footer = link.children.first(where: { $0.string("key") == "footer" }) else { return nil }
            self.title = MoonText(text, slot: "title")
            self.detail = MoonText(body, slot: "detail")
            bold = title.props["style"]?["weight"]?.string == "bold"
            primary = detail.props["style"]?["color"]?.string == "primary"
            icon = preview.children.first { $0.kind == .icon }?.text
            let slots = Set(footer.children.compactMap(\.text))
            workspace = slots.contains("{workspace}")
            host = slots.contains("{host}")
            pull = slots.contains("{pull}")
            labels = slots.contains("{label}")
        }
    }
}
