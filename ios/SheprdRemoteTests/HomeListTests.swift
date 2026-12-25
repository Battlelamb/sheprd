import Observation
import SheprdRemoteCore
import UIKit
import XCTest
@testable import SheprdRemote

/// Home's UIKit list: rows keep their content until their agent changes,
/// a row's height is worked out once and holds, and an update that moves
/// rows waits for the list to come to rest.
@MainActor
final class HomeListTests: XCTestCase {
    private let now = Date(timeIntervalSince1970: 1_800_000_000)

    func testOnlineOnlyTracksLinkChangesWithCachedAgents() throws {
        let model = AppModel()
        model.fleet.startDemo()
        let store = model.agentScopeStore
        let saved = (store.onlineOnly, store.scope, model.tagFilter.tag, model.tagFilter.device)
        defer { (store.onlineOnly, store.scope, model.tagFilter.tag, model.tagFilter.device) = saved }
        store.scope = nil
        model.tagFilter.tag = nil
        model.tagFilter.device = nil
        store.onlineOnly = false
        func rows() -> Set<String> {
            Set(HomeTab.sections(model, sort: .priority, unreadOnly: false).0.flatMap(\.items).map(\.id))
        }
        let all = rows()
        XCTAssertFalse(all.isEmpty)
        let online = try XCTUnwrap(model.fleet.machines.first?.status)
        model.fleet.updateDemo { $0[0].status = .offline(reason: "Disconnected") }
        XCTAssertEqual(rows(), all)
        let device = try XCTUnwrap(model.fleet.machines.first?.id)
        XCTAssertTrue(model.fleet.signals.offlineDevices.contains(device))
        store.onlineOnly = true
        XCTAssertTrue(AgentScopeStore().onlineOnly)
        let remaining = rows()
        XCTAssertFalse(remaining.isEmpty)
        XCTAssertTrue(remaining.isStrictSubset(of: all))
        XCTAssertTrue(HomeTab.sections(model, sort: .priority, unreadOnly: true).1.isEmpty)
        model.fleet.updateDemo { $0[0].status = .connecting }
        XCTAssertEqual(rows(), remaining)
        model.fleet.updateDemo { $0[0].status = online }
        XCTAssertFalse(model.fleet.signals.offlineDevices.contains(device))
        XCTAssertEqual(rows(), all)
    }

    func testOfflineIconFollowsTheComputerWithoutChangingTheList() throws {
        let items = rows()
        let device = try XCTUnwrap(items.first?.device)
        let builder = HomeListBuilder()
        let style = HomeRowStyle(traits: UITraitCollection(preferredContentSizeCategory: .large), titleLines: 1, detailLines: 1)
        let online = state(builder, items)
        let offline = builder.state(
            sections(items), sort: .recent, folded: { _ in false }, unpaired: [], offlineDevices: [device],
            now: now, pullRequest: { _ in nil }
        )
        XCTAssertEqual(online.arrangement, offline.arrangement)
        let recovered = state(builder, items)
        for row in items {
            let content = try XCTUnwrap(offline.contents[row.id])
            let previous = try XCTUnwrap(online.contents[row.id])
            guard row.device == device else {
                XCTAssertTrue(content === previous)
                continue
            }
            XCTAssertFalse(previous.looks(like: content))
            XCTAssertTrue(content.face.accessibility.contains(String(localized: "Offline")))
            let layout = content.layout(style, width: 180, leading: 20, trailing: 20)
            XCTAssertGreaterThan(layout.offline.width, 0)
            XCTAssertGreaterThan(layout.offline.minX, layout.hostname.maxX)
            XCTAssertFalse(layout.offline.intersects(layout.glyph))
            if let card = content.cardLayout(style, width: 180, problem: nil) {
                XCTAssertGreaterThan(card.offline.minX, card.subtitle.maxX)
            }
            let restored = try XCTUnwrap(recovered.contents[row.id])
            XCTAssertTrue(previous.looks(like: restored))
            XCTAssertTrue(restored.layout(style, width: 180, leading: 20, trailing: 20).offline.isEmpty)
        }
    }

    func testLabelTapsFollowReusedButtonsAndToggleOnlyThatFilter() throws {
        let style = HomeRowStyle(traits: UITraitCollection(preferredContentSizeCategory: .large), titleLines: 1, detailLines: 1)
        let view = UIView(frame: CGRect(x: 0, y: 0, width: 200, height: 40))
        let store = AgentScopeStore()
        let labels = HomeLabelButtons()
        labels.filter = { store.toggleLabel($0) }
        labels.show(["Release", "Widgets"], in: view, style: style)
        labels.place([CGRect(x: 0, y: 0, width: 80, height: 24), CGRect(x: 90, y: 0, width: 80, height: 24)])
        let point = CGPoint(x: 120, y: 12)
        let button = try XCTUnwrap(view.hitTest(point, with: nil) as? UIButton)
        button.sendActions(for: .touchUpInside)
        XCTAssertEqual(store.label, "Widgets")
        labels.show(["Widgets", "Release"], in: view, style: style)
        button.sendActions(for: .touchUpInside)
        XCTAssertEqual(store.label, "Release")
        store.toggleLabel("RELEASE")
        XCTAssertNil(store.label)
        labels.show(["Widgets"], in: view, style: style)
        XCTAssertTrue(view.hitTest(point, with: nil) === view)
    }

    private func rows(now: Date? = nil) -> [HomeRow] {
        let now = now ?? self.now
        return DemoData.computers.flatMap { computer -> [HomeRow] in
            let workspaces = DemoData.home(of: computer.device, now: now)?.workspaces ?? []
            return workspaces.flatMap { workspace in
                workspace.chats.map { HomeRow.chat(ChatItem(computer: computer, workspace: workspace, chat: $0)) }
                    + workspace.terminals.filter { $0.agent != nil }
                    .map { HomeRow.agent(TerminalItem(computer: computer, workspace: workspace, terminal: $0)) }
            }
        }
    }

    private func sections(_ rows: [HomeRow]) -> [AgentSort.Section<HomeRow>] {
        var chats: [ChatItem] = [], agents: [TerminalItem] = []
        for row in rows {
            switch row {
            case let .chat(item): chats.append(item)
            case let .agent(item): agents.append(item)
            }
        }
        return HomeRow.sections(.recent, chats: chats, agents: agents)
    }

    private func state(_ builder: HomeListBuilder, _ rows: [HomeRow], folded: Set<String> = [], at now: Date? = nil) -> HomeListState {
        builder.state(
            sections(rows), sort: .recent, folded: { folded.contains($0) }, unpaired: [], now: now ?? self.now,
            pullRequest: { _ in nil }
        )
    }

    func testLuauAgentsMatchesNativeAndOnlyRedrawsChangedRows() async throws {
        let builder = HomeListBuilder()
        let luau = LuauAgents()
        await luau.preparation.prepare()
        var items = rows()
        builder.luau = luau
        let original = state(HomeListBuilder(), items)
        let first = state(builder, items)
        XCTAssertFalse(first.contents.isEmpty)
        XCTAssertEqual(first.arrangement, original.arrangement)
        XCTAssertEqual(luau.rowsDrawn, original.contents.count)
        for (id, content) in original.contents {
            let drawn = try XCTUnwrap(first.contents[id])
            XCTAssertTrue(content.looks(like: drawn), id)
            XCTAssertEqual(content.summarize, drawn.summarize)
        }
        let again = state(builder, items)
        XCTAssertEqual(luau.rowsDrawn, original.contents.count)
        for (id, content) in first.contents { XCTAssertTrue(again.contents[id] === content) }

        let index = try XCTUnwrap(items.firstIndex { if case .chat = $0 { true } else { false } })
        guard case let .chat(item) = items[index] else { return XCTFail("expected chat") }
        var chat = item.chat
        chat.unread = !(chat.unread ?? false)
        chat.labels = ["Release", "Widgets"]
        items[index] = .chat(ChatItem(computer: item.computer, workspace: item.workspace, chat: chat))
        let changed = state(HomeListBuilder(), items)
        let updated = state(builder, items)
        XCTAssertEqual(luau.rowsDrawn, original.contents.count + 1)
        for (id, content) in changed.contents {
            let drawn = try XCTUnwrap(updated.contents[id])
            XCTAssertTrue(content.looks(like: drawn), id)
            if id != items[index].id { XCTAssertTrue(drawn === first.contents[id]) }
        }
        let keys = Set(changed.sections.map(\.key))
        let folded = state(builder, items, folded: keys)
        XCTAssertEqual(folded.arrangement, state(HomeListBuilder(), items, folded: keys).arrangement)
        XCTAssertTrue(state(builder, []).sections.isEmpty)
        XCTAssertEqual(luau.failures, 0)
    }

    func testCompiledTemplatesSurviveRelaunchAndRecoverFromCorruption() async throws {
        let cache = URL.temporaryDirectory.appending(path: UUID().uuidString)
        defer { try? FileManager.default.removeItem(at: cache) }
        func launch() async -> LuauAgents {
            let luau = LuauAgents(preparation: .init(cache: cache))
            await luau.preparation.prepare()
            return luau
        }
        let cold = await launch()
        XCTAssertFalse(cold.cacheHit)
        XCTAssertEqual(cold.failures, 0)
        let warm = await launch()
        XCTAssertTrue(warm.cacheHit)
        let builder = HomeListBuilder()
        builder.luau = warm
        let sample = rows()
        let native = state(HomeListBuilder(), sample)
        let cached = state(builder, sample)
        XCTAssertEqual(native.arrangement, cached.arrangement)
        for (id, item) in native.contents {
            let row = try XCTUnwrap(cached.contents[id])
            XCTAssertTrue(row.looks(like: item))
        }
        let stored = try Data(contentsOf: cache)
        for item in native.contents.values where !item.face.title.isEmpty {
            XCTAssertNil(stored.range(of: Data(item.face.title.utf8)))
        }
        try Data([0, 1, 2]).write(to: cache)
        let recovered = await launch()
        XCTAssertFalse(recovered.cacheHit)
        XCTAssertEqual(recovered.failures, 0)
        let next = await launch()
        XCTAssertTrue(next.cacheHit)
    }

    func testImmediateOpenKeepsNativeRowsWithoutWakingEitherWindow() async throws {
        let cache = URL.temporaryDirectory.appending(path: UUID().uuidString)
        defer { try? FileManager.default.removeItem(at: cache) }
        let sample = rows()
        for cached in [false, true] {
            let loading = LuauAgents.Preparation(cache: cache)
            let windows = [HomeListBuilder(), HomeListBuilder()].map { builder in
                builder.luau = LuauAgents(preparation: loading)
                let initial = withObservationTracking {
                    state(builder, sample)
                } onChange: {
                    XCTFail("An equivalent template scheduled another list pass")
                }
                XCTAssertFalse(initial.contents.isEmpty)
                XCTAssertEqual(builder.luau?.rowsDrawn, 0)
                return (builder, initial)
            }
            await loading.prepare()
            XCTAssertTrue(loading.ready)
            for (builder, initial) in windows {
                XCTAssertEqual(builder.luau?.cacheHit, cached)
                let next = state(builder, sample)
                XCTAssertEqual(next.arrangement, initial.arrangement)
                XCTAssertEqual(builder.luau?.rowsDrawn, 0)
                for (id, item) in initial.contents { XCTAssertTrue(next.contents[id] === item) }

                // A later cache miss uses the published layout.
                _ = state(builder, sample, at: now.addingTimeInterval(60))
                XCTAssertEqual(builder.luau?.rowsDrawn, sample.count)
            }
        }
    }

    func testBindingsPreserveLiteralAgentTextAndStatus() async throws {
        let luau = LuauAgents()
        await luau.preparation.prepare()
        let source = state(HomeListBuilder(), rows())
        var face = try XCTUnwrap(source.contents.values.first?.face)
        face.title = "{title} 🐑 {detail}"
        face.detail = "{symbol} / {title}"
        face.trailing = .time("37m", unread: false)
        for terminal in [true, false] {
            for unread in [true, false] {
                face.unread = unread
                face.detailPrimary = unread
                face.symbol = terminal ? "apple.terminal" : "text.bubble"
                let expected = face
                luau.bind(&face, terminal: terminal)
                XCTAssertEqual(face, expected)
            }
        }
        XCTAssertEqual(luau.rowsDrawn, 4)
        XCTAssertEqual(luau.failures, 0)
    }

    #if DEBUG
    func testLuauWorkspaceAndHostSlotsAreIndependent() async throws {
        let folder = try XCTUnwrap(LuauLive.bundled("agents"))
        let source = try String(contentsOf: folder.appending(path: "main.luau"), encoding: .utf8)
        let luau = LuauAgents(preparation: .init(cache: nil))
        var workspace = try terminalWorkspace()
        workspace.label = "WorktreeName"
        var computer = DemoData.studio
        computer.name = "ComputerName"
        let terminal = try XCTUnwrap(workspace.terminals.first)
        let row = HomeRow.agent(TerminalItem(computer: computer, workspace: workspace, terminal: terminal))
        for showWorkspace in [true, false] {
            for showHost in [true, false] {
                var script = source
                if !showWorkspace { script = script.replacingOccurrences(of: "{workspace}", with: "") }
                if !showHost { script = script.replacingOccurrences(of: "{host}", with: "") }
                let problem = await luau.preparation.reload(overlay: script)
                XCTAssertNil(problem)
                let face = HomeRowContent.make(row, grouped: false, pullRequest: nil, now: now, luau: luau).face
                XCTAssertEqual(face.place?.text, showWorkspace ? workspace.label : nil)
                XCTAssertEqual(face.hostname, showHost ? computer.name : nil)
                XCTAssertEqual(face.accessibility.contains(workspace.label), showWorkspace)
                XCTAssertEqual(face.accessibility.contains(computer.name), showHost)
                XCTAssertFalse(face.accessibility.contains("Claude"))
            }
        }
    }

    func testVoiceOverUsesBoundChatAndTerminalTextAndOmitsHiddenFooter() async throws {
        let folder = try XCTUnwrap(LuauLive.bundled("agents"))
        var source = try String(contentsOf: folder.appending(path: "main.luau"), encoding: .utf8)
            .replacingOccurrences(of: "{title}", with: "Edited {title}")
            .replacingOccurrences(of: "{detail}", with: "Preview {detail}")
        for slot in ["workspace", "host", "pull", "label"] {
            source = source.replacingOccurrences(of: "{\(slot)}", with: "")
        }
        let luau = LuauAgents(preparation: .init(cache: nil))
        let problem = await luau.preparation.reload(overlay: source)
        XCTAssertNil(problem)

        var workspace = try terminalWorkspace()
        workspace.label = "HiddenWorkspace"
        workspace.labels = ["HiddenTag"]
        workspace.unopenedCommits = 1
        var computer = DemoData.studio
        computer.name = "HiddenComputer"
        let chat = try XCTUnwrap(rows().compactMap { row -> Home.ChatRow? in
            if case let .chat(item) = row, item.question == nil { item.chat } else { nil }
        }.first)
        let terminal = try XCTUnwrap(workspace.terminals.first)
        let sample: [HomeRow] = [
            .chat(ChatItem(computer: computer, workspace: workspace, chat: chat)),
            .agent(TerminalItem(computer: computer, workspace: workspace, terminal: terminal)),
        ]
        for row in sample {
            func label(_ engine: LuauAgents?) -> String {
                HomeRowContent.make(row, grouped: false, pullRequest: nil, now: now, luau: engine).face.accessibility
            }
            let native = label(nil)
            let edited = label(luau)
            XCTAssertTrue(edited.contains("Edited "))
            XCTAssertTrue(edited.contains("Preview "))
            for hidden in [computer.name, workspace.label, "HiddenTag", String(localized: "No pull request")] {
                XCTAssertTrue(native.contains(hidden), hidden)
                XCTAssertFalse(edited.contains(hidden), hidden)
            }
        }
    }

    func testChangesToAnyTemplateVariantInvalidateNativeRows() async throws {
        let folder = try XCTUnwrap(LuauLive.bundled("agents"))
        let source = try String(contentsOf: folder.appending(path: "main.luau"), encoding: .utf8)
        let plan = LuauAgents.Preparation(cache: nil)
        await plan.prepare()
        XCTAssertTrue(plan.ready)
        let edits = [
            ("{title}", "New {title}"), ("{count}", "Total {count}"),
            ("{detail}", "More {detail}"), ("{symbol}", "star"),
            ("apple.terminal", "folder"), ("bold", "regular"), ("primary", "secondary"),
            ("{workspace}", "none"), ("{host}", "none"), ("{label}", "none"), ("{pull}", "none"),
        ]
        for (from, to) in edits {
            let changed = source.replacingOccurrences(of: from, with: to)
            let problem = await plan.reload(overlay: changed)
            XCTAssertNil(problem, from)
            XCTAssertNotEqual(plan.layoutRevision, 0, from)
        }
        let reset = await plan.reload(overlay: nil)
        XCTAssertNil(reset)
        XCTAssertEqual(plan.layoutRevision, 0)
    }

    func testLiveAgentsReloadInvalidatesCachedRowsAndFallsBackSafely() async throws {
        let screen = "agents"
        let folder = try XCTUnwrap(LuauLive.bundled(screen))
        let script = try String(contentsOf: folder.appending(path: "main.luau"), encoding: .utf8)
        let luau = LuauAgents()
        await luau.preparation.prepare()
        defer { try? FileManager.default.removeItem(at: LuauLive.overlay(screen)) }
        let builder = HomeListBuilder()
        builder.luau = luau
        let sample = rows()
        let first = state(builder, sample)
        let item = try XCTUnwrap(first.contents.values.first)
        let changed = script.replacingOccurrences(of: #""{title}", key"#, with: #""Edited {title}", key"#)
        let report = await LuauLive.shared.apply(screen: screen, files: ["main.luau": changed])
        XCTAssertTrue(report.shown)
        XCTAssertEqual(report.problems, [])
        let edited = state(builder, sample)
        XCTAssertEqual(edited.contents[item.id]?.face.title, "Edited " + item.face.title)
        XCTAssertEqual(edited.contents[item.id]?.route, item.route)
        let reopened = LuauAgents.Preparation()
        await reopened.prepare()
        let second = HomeListBuilder()
        second.luau = LuauAgents(preparation: reopened)
        XCTAssertEqual(state(second, sample).contents[item.id]?.face.title, "Edited " + item.face.title)
        XCTAssertFalse(second.luau?.cacheHit ?? true)
        second.luau = nil
        LuauLive.shared.agents = luau

        let missingFooter = script.replacingOccurrences(of: #"key = "footer""#, with: #"key = "other""#)
        let rejected = await LuauLive.shared.apply(screen: screen, files: ["main.luau": missingFooter])
        XCTAssertTrue(rejected.shown)
        XCTAssertTrue(rejected.problems.contains { $0.contains("org.sheprd.agents.v3") })
        XCTAssertEqual(state(builder, sample).contents[item.id]?.face, item.face)

        let broken = await LuauLive.shared.apply(screen: screen, files: ["main.luau": "return mod {"])
        XCTAssertFalse(broken.problems.isEmpty)
        XCTAssertEqual(state(builder, sample).contents[item.id]?.face, item.face)
        XCTAssertEqual(luau.failures, 1)
        _ = await LuauLive.shared.apply(screen: screen, files: [:])
        XCTAssertEqual(state(builder, sample).contents[item.id]?.face, item.face)
        XCTAssertEqual(luau.failures, 0)
    }
    #endif

    func testAgentsEngineSwitchesOnTheSameTable() async throws {
        let controller = HomeListController(model: AppModel(), window: nil)
        controller.loadViewIfNeeded()
        let groups = sections(rows())
        let feed = HomeListFeed(sort: .recent) { (groups, []) }
        func show(_ engine: ScreenEngine) {
            controller.show(feed, titleLines: 1, detailLines: 2, engine: engine)
            controller.refresh()
        }
        show(.swift)
        let native = controller.state
        XCTAssertNil(controller.luau)
        show(.luau)
        await controller.luau?.preparation.prepare()
        XCTAssertTrue(controller.luau?.preparation.ready == true)
        XCTAssertEqual(controller.luau?.rowsDrawn, 0)
        XCTAssertEqual(controller.luau?.failures, 0)
        XCTAssertEqual(controller.state.arrangement, native.arrangement)
        show(.swift)
        XCTAssertNil(controller.luau)
        XCTAssertEqual(controller.state.arrangement, native.arrangement)
    }

    func testUnchangedRowsKeepTheirContent() throws {
        let builder = HomeListBuilder()
        let rows = rows()
        XCTAssertGreaterThan(rows.count, 2, "the demo lists several agents")
        let first = state(builder, rows)
        let again = state(builder, rows)
        for (id, content) in first.contents {
            XCTAssertTrue(again.contents[id] === content, "\(id) was built again though nothing changed")
        }

        // One chat goes unread: only its row is built again.
        var changed = rows
        guard let index = changed.firstIndex(where: { if case .chat = $0 { true } else { false } }),
              case var .chat(item) = changed[index] else { return XCTFail("the demo has a chat") }
        var chat = item.chat
        chat.unread = !(chat.unread ?? false)
        item = ChatItem(computer: item.computer, workspace: item.workspace, chat: chat)
        changed[index] = .chat(item)
        let after = state(builder, changed)
        for (id, content) in after.contents where id != changed[index].id {
            XCTAssertTrue(first.contents[id] === content, "\(id) was built again though it did not change")
        }
        let old = try XCTUnwrap(first.contents[changed[index].id])
        let new = try XCTUnwrap(after.contents[changed[index].id])
        XCTAssertFalse(old.looks(like: new), "the unread row draws differently")
        XCTAssertEqual(after.arrangement, first.arrangement, "no row moved")
    }

    func testAMinuteLaterRowsAreBuiltAgain() {
        let builder = HomeListBuilder()
        let rows = rows()
        let first = state(builder, rows)
        let later = state(builder, rows, at: now.addingTimeInterval(61))
        XCTAssertTrue(first.contents.contains { later.contents[$0.key] !== $0.value }, "times such as 5m age")
    }

    func testRecentCountsDistinctListedHostsEvenWhenFolded() throws {
        let sample = try XCTUnwrap(rows().compactMap { row -> ChatItem? in
            if case let .chat(item) = row { item } else { nil }
        }.first)
        func chat(_ host: String, _ pane: String, favorite: Bool = false) -> HomeRow {
            var computer = sample.computer
            computer.device = host
            var chat = sample.chat
            chat.pane = pane
            chat.favorite = favorite
            return .chat(ChatItem(computer: computer, workspace: sample.workspace, chat: chat))
        }

        let builder = HomeListBuilder()
        let single = [chat("a", "1"), chat("a", "2"), chat("b", "3", favorite: true)]
        XCTAssertEqual(state(builder, single).sections.map(\.countLabel), ["1", "2"])
        let multi = single + [chat("c", "4"), chat("d", "5")]
        let recent = try XCTUnwrap(state(builder, multi).sections.last)
        XCTAssertEqual(recent.countLabel, "4 on 3 hosts")
        let folded = state(builder, multi, folded: [recent.key])
        XCTAssertEqual(folded.sections.last?.countLabel, recent.countLabel)
    }

    func testAFoldedSectionKeepsItsCountButNoRows() {
        let builder = HomeListBuilder()
        let rows = rows()
        let keys = Set(sections(rows).map { ChatList.key($0, sort: .recent) })
        let folded = state(builder, rows, folded: keys)
        XCTAssertTrue(folded.sections.allSatisfy(\.rows.isEmpty))
        XCTAssertEqual(folded.sections.reduce(0) { $0 + $1.count }, rows.count)
        XCTAssertTrue(folded.contents.isEmpty)
    }

    func testTheLastRowAndOnesBeforeACardHaveNoSeparator() {
        let builder = HomeListBuilder()
        let state = state(builder, rows())
        for ids in state.sections.map(\.rows) where !ids.isEmpty {
            XCTAssertTrue(state.unseparated.contains(ids[ids.count - 1]))
            for (index, id) in ids.dropLast().enumerated() {
                let beforeCard = state.contents[ids[index + 1]]?.card != nil
                XCTAssertEqual(state.unseparated.contains(id), beforeCard, id)
            }
        }
    }

    func testAQuestionIsACardAndAWorkingTurnCountsInItsLine() throws {
        let contents = state(HomeListBuilder(), rows()).contents.values
        for content in contents {
            guard content.id.hasPrefix("chat/"), case let .chat(item)? = rows().first(where: { $0.id == content.id }) else { continue }
            XCTAssertEqual(content.card != nil, item.question != nil, content.id)
            if item.working, item.chat.summary?.turnStartedMs != nil {
                guard case .running? = content.face.line?.clock else { return XCTFail("\(content.id) works without its time") }
                XCTAssertEqual(content.face.trailing, .none, "\(content.id) says its time twice")
            }
        }
    }

    /// A demo chat's row with its summary as `change` leaves it.
    private func content(lastAnswer: Date? = nil, _ change: (inout Home.ChatRow) -> Void) throws -> HomeRowContent {
        let item = try XCTUnwrap(rows().compactMap { row -> ChatItem? in
            if case let .chat(item) = row, item.question == nil { item } else { nil }
        }.first)
        var chat = item.chat
        chat.status = .idle
        chat.unread = nil
        change(&chat)
        let row = HomeRow.chat(ChatItem(computer: item.computer, workspace: item.workspace, chat: chat, lastAnswer: lastAnswer))
        return HomeRowContent.make(row, grouped: false, pullRequest: nil, now: now)
    }

    func testFooterPairsWorktreeWithPullAndHostnameWithStatus() throws {
        let sample = try XCTUnwrap(rows().compactMap { row -> ChatItem? in
            if case let .chat(item) = row, item.question == nil { item } else { nil }
        }.first)
        var computer = sample.computer
        computer.name = "Build Mac"
        var workspace = sample.workspace
        workspace.label = String(repeating: "long workspace ", count: 12)
        workspace.unopenedCommits = nil
        var chat = sample.chat
        chat.summary = nil
        chat.status = .idle
        chat.unread = false
        chat.title = "Check the footer"
        chat.agent = "codex"
        let row = HomeRow.chat(ChatItem(computer: computer, workspace: workspace, chat: chat, lastAnswer: .now))
        let pull = Home.PullRequest(number: 100, url: "https://example.org/100", tone: .merged)
        let content = HomeRowContent.make(row, grouped: false, pullRequest: pull, now: now)
        XCTAssertEqual(content.face.hostname, computer.name)
        XCTAssertFalse(content.face.accessibility.contains("Codex"))
        XCTAssertTrue(content.face.accessibility.contains(computer.name))
        let style = HomeRowStyle(traits: UITraitCollection(preferredContentSizeCategory: .large), titleLines: 1, detailLines: 1)
        let layout = content.layout(style, width: 360, leading: 20, trailing: 20)
        XCTAssertGreaterThan(layout.place.minY, layout.detail.maxY)
        XCTAssertGreaterThan(layout.place.height, style.caption.lineHeight * 2)
        XCTAssertEqual(layout.place.height, TextMeasure.height(content.text(style).place, width: layout.place.width, lines: 0))
        XCTAssertGreaterThan(layout.hostname.minY, layout.place.maxY)
        XCTAssertEqual(layout.place.midY, layout.pill.midY, accuracy: 1)
        XCTAssertEqual(layout.place.maxX + HomeRowStyle.itemGap, layout.pill.minX, accuracy: 0.5)
        XCTAssertEqual(layout.pill.maxX, layout.detail.maxX, accuracy: 0.5)
        XCTAssertGreaterThan(layout.hostname.minY, layout.pill.maxY)
        XCTAssertEqual(layout.hostname.minX, layout.place.minX)
        XCTAssertEqual(layout.hostname.midY, layout.status.midY, accuracy: 1)
        XCTAssertLessThan(layout.hostname.maxX, layout.glyph.minX)
        XCTAssertEqual(layout.status.maxX, layout.detail.maxX, accuracy: 0.5)

        let narrow = content.layout(style, width: 125, leading: 20, trailing: 20)
        XCTAssertGreaterThan(narrow.pill.minY, narrow.place.maxY)
        XCTAssertGreaterThan(narrow.hostname.minY, narrow.pill.maxY)
        XCTAssertGreaterThan(narrow.status.minY, narrow.hostname.maxY)

        let grouped = HomeRowContent.make(row, grouped: true, pullRequest: nil, now: now)
        let compact = grouped.layout(style, width: 360, leading: 20, trailing: 20)
        XCTAssertEqual(compact.place, .zero)
        XCTAssertEqual(compact.hostname.width, layout.hostname.width)
        XCTAssertLessThan(compact.hostname.minY, layout.hostname.minY)
        XCTAssertEqual(compact.status.maxX, layout.status.maxX)
    }

    func testFooterHidesOnlyGeneratedWorktreeLabels() throws {
        var workspace = try XCTUnwrap(DemoData.home(of: DemoData.studio.device, now: now)?.workspaces.first {
            $0.worktree?.linked == true
        })
        workspace.branch = "worktree/calm-river-0042"
        for label in ["green-meadow-a5eb", "worktree-green-forest-0c5b", "worktree/calm-river-0042", "sheprd/calm-river-0042"] {
            workspace.label = label
            XCTAssertNil(HomeRowContent.Part(workspace), label)
        }
        workspace.worktree?.linked = false
        XCTAssertNotNil(HomeRowContent.Part(workspace))
        workspace.worktree?.linked = true
        for label in ["Fix the iOS footer", "feat/ios-push", "green-meadow-123g", "Green-Meadow-a5eb"] {
            workspace.label = label
            XCTAssertEqual(HomeRowContent.Part(workspace)?.text, label)
        }
    }

    func testFooterKeepsHostnameWithoutAgentAtLargeType() throws {
        let style = HomeRowStyle(traits: UITraitCollection(preferredContentSizeCategory: .accessibilityExtraLarge),
                                 titleLines: 1, detailLines: 1)
        let unnamed = try content { $0.agent = nil }
        let layout = unnamed.layout(style, width: 180, leading: 20, trailing: 20)
        XCTAssertGreaterThan(layout.hostname.width, 0)
        XCTAssertGreaterThan(layout.status.minY, layout.hostname.maxY)
        XCTAssertLessThanOrEqual(layout.status.maxY, layout.height)
    }

    func testReadFailureKeepsItsLineAndButtonWithoutARail() throws {
        let traits = UITraitCollection(preferredContentSizeCategory: .large)
        let style = HomeRowStyle(traits: traits, titleLines: 1, detailLines: 1)
        let layout = { (content: HomeRowContent) in content.layout(style, width: 360, leading: 20, trailing: 20) }
        let answered = now.addingTimeInterval(-660)
        let failed = try content(lastAnswer: answered) {
            $0.summary?.standing = .failed
            $0.summary?.status = .failed(message: "agent stopped answering", restarts: true)
        }
        XCTAssertEqual(failed.face.line?.words, "Failed · agent stopped answering")
        XCTAssertNil(failed.face.rail)
        XCTAssertEqual(failed.face.trailing, .time("11m", unread: false))
        let shown = layout(failed)
        XCTAssertGreaterThanOrEqual(shown.status.minY, shown.detail.maxY)
        XCTAssertGreaterThanOrEqual(shown.button.minY, max(shown.status.maxY, shown.place.maxY))
        XCTAssertLessThanOrEqual(shown.button.maxY, shown.height)

        let older = try content { $0.summary?.status = .failed(message: "", restarts: false) }
        XCTAssertNil(older.face.line?.action, "only a computer that can restart it is asked to")
        XCTAssertEqual(layout(older).button, .zero)
        XCTAssertLessThan(layout(older).height, shown.height)
    }

    func testReadBackgroundWorkKeepsItsStatusWithoutARail() throws {
        let answered = now.addingTimeInterval(-180)
        let finished = try content(lastAnswer: answered) { $0.unread = true }
        XCTAssertEqual(finished.face.line?.text(at: now), "Finished 3m ago")
        XCTAssertEqual(finished.face.trailing, .none)
        XCTAssertTrue(finished.face.unread)
        let background = try content(lastAnswer: answered) { $0.summary?.running = 1 }
        XCTAssertNil(background.face.rail)
        XCTAssertFalse(background.face.dashedRail)
        XCTAssertEqual(background.face.line?.glyph, .background)
        XCTAssertEqual(background.face.trailing, .time("3m", unread: false))
    }

    func testARowsLayoutIsWorkedOutOnceAndFitsItsText() throws {
        let traits = UITraitCollection(preferredContentSizeCategory: .large)
        let one = HomeRowStyle(traits: traits, titleLines: 1, detailLines: 1)
        let five = HomeRowStyle(traits: traits, titleLines: 5, detailLines: 5)
        let contents = state(HomeListBuilder(), rows()).contents.values.filter { $0.card == nil }
        XCTAssertFalse(contents.isEmpty)
        for content in contents {
            let short = content.layout(one, width: 360, leading: 20, trailing: 20)
            XCTAssertGreaterThanOrEqual(short.height, HomeRowStyle.minimumHeight)
            XCTAssertEqual(content.layout(one, width: 360, leading: 20, trailing: 20).height, short.height)
            let tall = content.layout(five, width: 360, leading: 20, trailing: 20)
            XCTAssertGreaterThanOrEqual(tall.height, short.height, "more lines never shorten a row")
            // Everything sits inside the row, the text right of the leading rail.
            for frame in [short.title, short.detail, short.rail] {
                XCTAssertGreaterThanOrEqual(frame.minY, 0, content.id)
                XCTAssertLessThanOrEqual(frame.maxY, short.height, content.id)
            }
            XCTAssertGreaterThan(short.title.minX, short.rail.maxX)
            XCTAssertLessThanOrEqual(short.title.maxX, short.accessory.minX)
            if content.face.place != nil {
                XCTAssertGreaterThanOrEqual(short.place.minY, short.detail.maxY, content.id)
                XCTAssertLessThanOrEqual(short.place.maxY, short.height, content.id)
            }
            XCTAssertEqual(short.accessory.midY, short.height / 2, accuracy: 0.5, content.id)
            XCTAssertGreaterThan(short.accessory.minX, short.detail.maxX, content.id)
            if short.time.width > 0 {
                XCTAssertEqual(short.time.maxX, short.detail.maxX, accuracy: 0.5, content.id)
            }
        }
    }

    func testUnreadRailKeepsChevronAndTitleSpace() throws {
        let read = try content { $0.unread = false }
        let unread = try content { $0.unread = true }
        XCTAssertNil(read.face.rail)
        XCTAssertEqual(unread.face.rail, .done)
        XCTAssertTrue(unread.face.accessibility.contains(String(localized: "Unread")))
        let style = HomeRowStyle(traits: UITraitCollection(preferredContentSizeCategory: .large), titleLines: 2, detailLines: 3)
        let chevron = try XCTUnwrap(style.chevron)
        for width: CGFloat in [274, 361] {
            let before = read.layout(style, width: width, leading: 20, trailing: 20)
            let after = unread.layout(style, width: width, leading: 20, trailing: 20)
            XCTAssertEqual(before.accessory.size, chevron.size)
            XCTAssertEqual(after.accessory.size, chevron.size)
            XCTAssertEqual(after.accessory.midX, before.accessory.midX, accuracy: 0.5)
            XCTAssertEqual(after.accessory.midY, after.height / 2, accuracy: 0.5)
            XCTAssertEqual(after.title.width, before.title.width)
            XCTAssertEqual(after.title.maxX, after.detail.maxX)
        }
    }

    func testTheListReadsTheModelButNotWhileScrolling() throws {
        final class Rows { var rows: [HomeRow] = [] }
        let source = Rows()
        source.rows = rows()
        let controller = HomeListController(model: AppModel(), window: nil)
        controller.loadViewIfNeeded()
        let sections = sections
        controller.show(
            HomeListFeed(sort: .recent) { (sections(source.rows), []) },
            titleLines: RowLines.titleDefault, detailLines: RowLines.detailDefault
        )
        controller.refresh()
        let listed = { controller.state.sections.reduce(0) { $0 + $1.rows.count } }
        XCTAssertEqual(listed(), source.rows.count)

        // A row goes while the person scrolls: nothing moves until the
        // list comes to rest.
        source.rows.removeLast()
        controller.isScrolling = { true }
        controller.modelChanged()
        XCTAssertTrue(controller.stale)
        XCTAssertEqual(listed(), source.rows.count + 1)

        controller.isScrolling = { false }
        controller.refresh()
        XCTAssertFalse(controller.stale)
        XCTAssertEqual(listed(), source.rows.count)
    }

    private func terminalWorkspace() throws -> Home.Workspace {
        // The demo can contain only plain shells. Supply the detected agent this test needs.
        let json = """
        {"id":"w1","label":"app","cwd":"/tmp/app","chats":[],"terminals":[
            {"tab":"t1","label":"tests","zoomed":false,"panes":[{"pane":"p1","focused":true}],
             "agent":{"name":"claude","status":"working","pane":"p1","title":"Run suite","preview":"14 passed"}}
        ]}
        """
        return try JSONDecoder().decode(Home.Workspace.self, from: Data(json.utf8))
    }

    func testRailTracksReadStateWhileTheAgentKeepsWorking() throws {
        let workspace = try terminalWorkspace()
        var terminal = try XCTUnwrap(workspace.terminals.first)
        for unread in [true, false] {
            let chat = try content {
                $0.summary?.standing = .working
                $0.unread = unread
            }
            XCTAssertEqual(chat.face.line?.glyph, .working)
            XCTAssertEqual(chat.face.rail, unread ? .working : nil)

            terminal.agent?.unread = unread
            let row = HomeRow.agent(TerminalItem(computer: DemoData.studio, workspace: workspace, terminal: terminal))
            let content = HomeRowContent.make(row, grouped: false, pullRequest: nil, now: now)
            let face = content.face
            XCTAssertEqual(face.hostname, DemoData.studio.name)
            let style = HomeRowStyle(traits: UITraitCollection(preferredContentSizeCategory: .large), titleLines: 1, detailLines: 1)
            let layout = content.layout(style, width: 360, leading: 20, trailing: 20)
            XCTAssertEqual(layout.hostname.midY, layout.time.midY, accuracy: 1)
            XCTAssertLessThan(layout.hostname.maxX, layout.time.minX)
            XCTAssertEqual(face.rail, unread ? .working : nil)
            XCTAssertEqual(face.trailing, .status(.working))
            XCTAssertEqual(face.accessibility.contains(String(localized: "Unread")), unread)
        }
        XCTAssertEqual(Home.AgentStatus.unknown.unreadRail(unread: true), .done)
        XCTAssertEqual(Home.AgentStatus.blocked.unreadRail(unread: true), .blocked)
    }

    func testTerminalPreviewKeepsCustomTabNameWhenWorkspaceHidden() throws {
        let workspace = try terminalWorkspace()
        let named = try XCTUnwrap(workspace.terminals.first)

        // Custom tab name stays visible alongside screen preview when grouped under workspace.
        let namedItem = TerminalItem(computer: DemoData.studio, workspace: workspace, terminal: named)
        XCTAssertEqual(RowText.terminalPreview(of: namedItem, showsWorkspace: false), "tests · 14 passed")
        XCTAssertEqual(RowText.terminalPreview(of: namedItem, showsWorkspace: true), "14 passed")

        // Numbered or duplicate tab labels are omitted rather than repeated.
        var numbered = named
        numbered.label = "2"
        let numberedItem = TerminalItem(computer: DemoData.studio, workspace: workspace, terminal: numbered)
        XCTAssertEqual(RowText.terminalPreview(of: numberedItem, showsWorkspace: false), "14 passed")

        var duplicate = named
        duplicate.label = "Run suite"
        let duplicateItem = TerminalItem(computer: DemoData.studio, workspace: workspace, terminal: duplicate)
        XCTAssertEqual(RowText.terminalPreview(of: duplicateItem, showsWorkspace: false), "14 passed")

        // Without a screen preview, the custom tab label stands on its own.
        var noPreview = named
        noPreview.agent?.preview = nil
        let noPreviewItem = TerminalItem(computer: DemoData.studio, workspace: workspace, terminal: noPreview)
        XCTAssertEqual(RowText.terminalPreview(of: noPreviewItem, showsWorkspace: false), "tests")
    }

    func testDifferentiateWithoutColorUsesDistinctStatusSymbolsAndFits() throws {
        let symbols = [
            Home.AgentStatus.blocked.railSymbol,
            Home.AgentStatus.working.railSymbol,
            Home.AgentStatus.done.railSymbol,
        ].compactMap { $0 }
        XCTAssertEqual(Set(symbols).count, 3, "blocked, working, and done must use distinct shapes")
        XCTAssertNil(Home.AgentStatus.idle.railSymbol)
        XCTAssertNil(Home.AgentStatus.unknown.railSymbol)

        let traits = UITraitCollection(preferredContentSizeCategory: .large)
        let style = HomeRowStyle(traits: traits, titleLines: 1, detailLines: 1, differentiateWithoutColor: true)
        let contents = state(HomeListBuilder(), rows()).contents.values.filter { $0.card == nil }
        XCTAssertFalse(contents.isEmpty)
        for content in contents {
            let layout = content.layout(style, width: 360, leading: 20, trailing: 20)
            XCTAssertEqual(layout.rail.width, HomeRowStyle.railSymbolSide)
            XCTAssertEqual(layout.rail.height, HomeRowStyle.railSymbolSide)
            XCTAssertGreaterThanOrEqual(layout.rail.minX, 0, content.id)
            XCTAssertLessThan(layout.rail.maxX, layout.title.minX, content.id)
            XCTAssertGreaterThanOrEqual(layout.rail.minY, 0, content.id)
            XCTAssertLessThanOrEqual(layout.rail.maxY, layout.height, content.id)
        }
    }
}
