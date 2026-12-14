import Foundation
import MoonKit
import XCTest
@testable import SheprdRemote

/// Agents' Luau components on the phone: the cases in
/// `design/components/fixtures`, which the desktop and Android replay too.
@MainActor
final class ChatComponentTests: XCTestCase {
    private static let names = ["merge", "kit", "nothing"]
    private var fixtures: URL {
        URL(filePath: #filePath).deletingLastPathComponent().deletingLastPathComponent().deletingLastPathComponent()
            .appending(path: "design/components/fixtures")
    }

    private func source(_ name: String) throws -> String {
        try String(contentsOf: fixtures.appending(path: "\(name).luau"), encoding: .utf8)
    }

    private func steps(_ name: String) throws -> [[String: Any]] {
        let data = try Data(contentsOf: fixtures.appending(path: "\(name).json"))
        return try XCTUnwrap(JSONSerialization.jsonObject(with: data) as? [[String: Any]])
    }

    /// The kit's own answers are the ones the fixtures hold.
    func testTheKitAnswersAsTheFixturesSay() throws {
        let kit = try XCTUnwrap(ChatComponent.dialect?.chunks.first)
        let plain = Dialect([kit, .init(name: "echo.luau", source: """
            local kit = ...
            local ui, mod, send = ui, mod, send
            return function()
                kit.init()
                local function show(effects)
                    return { effects = effects, view = kit.view() }
                end
                return mod {
                    init = function() return {}, { send "app:step" (show()) } end,
                    view = function() return ui.column {} end,
                    update = function(_, event) return nil, { send "app:step" (show(kit.update(event.msg))) } end,
                }
            end
            """)])
        for name in Self.names {
            let workspace = Workspace(program: try source(name), dialect: plain)
            var told: [LuauValue] = []
            workspace.answer = { _, message, _ in told.append(message); return true }
            workspace.reload()
            for (index, step) in try steps(name).enumerated() {
                if let send = step["send"] { workspace.send(.fields(["msg": value(send)]), to: Workspace.shell) }
                XCTAssertEqual(workspace.problems, [:], "\(name) \(index)")
                let answer = try XCTUnwrap(told.last, "\(name) \(index)")
                XCTAssertEqual(told.count, index + 1, name)
                XCTAssertEqual(answer["view"], step["view"].flatMap(present).map(value), "\(name) \(index)")
                XCTAssertEqual(answer["effects"]?.array ?? [], (step["effects"] as? [Any] ?? []).map(value), "\(name) \(index)")
            }
        }
    }

    /// And every one of them draws with elements MoonUI has.
    func testEveryFixtureDraws() throws {
        for name in Self.names {
            let workspace = Workspace(program: try source(name), dialect: try XCTUnwrap(ChatComponent.dialect))
            workspace.answer = { _, _, _ in true }
            workspace.reload()
            for (index, step) in try steps(name).enumerated() {
                if let send = step["send"] { workspace.send(.fields(["msg": value(send)]), to: Workspace.shell) }
                XCTAssertEqual(workspace.problems, [:], "\(name) \(index)")
                XCTAssertEqual(workspace.drawing(of: Workspace.shell).tree?.problems, [], "\(name) \(index)")
                XCTAssertEqual(workspace.warnings, [:], "\(name) \(index)")
            }
        }
    }

    func testATapPutsItsResultInTheMessageBox() async throws {
        let components = ChatComponents()
        let component = components.component("md/1/0", source: try source("merge"))
        let workspace = try await settled(component)
        XCTAssertNil(component.problem)
        workspace.send(.fields(["id": .string("note"), "value": .string("after lunch")]), to: Workspace.shell)
        try await settled(component)
        XCTAssertEqual(components.results, [])
        workspace.send(.fields(["msg": .string("go")]), to: Workspace.shell)
        try await settled(component)
        XCTAssertEqual(components.takeResults(), ["""
            The component sent a result: "Merge #12"
            ```json
            {"how":"Merge","note":"after lunch","pull_requests":["#12"]}
            ```
            """])
        XCTAssertEqual(components.results, [])
        // The same row keeps its component, and its state.
        XCTAssertTrue(components.component("md/1/0", source: try source("merge")) === component)
    }

    func testOneTapSendsOneResult() async throws {
        let components = ChatComponents()
        let component = components.component("a", source: """
            return sheprd.mod {
              init = function() return {} end,
              update = function(state, msg) return state, { sheprd.send(msg), sheprd.send("again") } end,
              view = function() return require("@sheprd/ui").text("x") end,
            }
            """)
        let workspace = try await settled(component)
        workspace.send(.fields(["msg": .string("one")]), to: Workspace.shell)
        workspace.send(.fields(["msg": .string("two")]), to: Workspace.shell)
        try await settled(component)
        XCTAssertEqual(components.results, ["one", "two"].map { "The component sent a result: \"\($0)\"" })
    }

    private let ticking = """
        return sheprd.mod {
          init = function() return { n = 0 } end,
          update = function(state, msg)
            if msg == "go" then return state, { sheprd.timer(1, "tick"), sheprd.timer(1, "tick") } end
            state.n += 1
            return state, { sheprd.send("unasked") }
          end,
          view = function(state) return require("@sheprd/ui").text("n" .. state.n) end,
        }
        """

    func testATimerRunsButCannotSend() async throws {
        let components = ChatComponents()
        let component = components.component("a", source: ticking)
        let workspace = try await settled(component)
        workspace.send(.fields(["msg": .string("go")]), to: Workspace.shell)
        try await Task.sleep(for: .seconds(1.6))
        XCTAssertNil(component.problem)
        XCTAssertEqual(workspace.drawing(of: Workspace.shell).tree?.text, "n1")
        XCTAssertEqual(components.results, [])
    }

    func testATimerWaitsForTheChatToShow() async throws {
        let components = ChatComponents()
        let component = components.component("a", source: ticking)
        let workspace = try await settled(component)
        workspace.send(.fields(["msg": .string("go")]), to: Workspace.shell)
        try await settled(component)
        components.onScreen = false
        try await Task.sleep(for: .seconds(1.6))
        XCTAssertEqual(workspace.drawing(of: Workspace.shell).tree?.text, "n0")
        components.onScreen = true
        try await settled(component)
        XCTAssertEqual(workspace.drawing(of: Workspace.shell).tree?.text, "n1")
    }

    /// Leaving the app does not make the chat disappear, but its timers wait.
    func testAChatIsOffScreenWhileTheAppIsNotInUse() {
        let store = ChatStore(key: .sample, sample: .sample)
        let controller = ChatTableController(key: .sample, store: store, model: AppModel())
        controller.loadViewIfNeeded()
        controller.viewWillAppear(false)
        XCTAssertTrue(store.components.onScreen)
        controller.active = false
        XCTAssertFalse(store.components.onScreen)
        controller.viewDidDisappear(false)
        controller.active = true
        XCTAssertFalse(store.components.onScreen)
        controller.viewWillAppear(false)
        XCTAssertTrue(store.components.onScreen)
    }

    /// One that works nearly as long as it may and always sets another timer
    /// stops by itself, and the main thread never waits for it.
    func testTimersCannotKeepItRunning() async throws {
        let components = ChatComponents()
        let component = components.component("a", source: """
            return sheprd.mod {
              init = function() return { n = 0 } end,
              update = function(state, msg)
                if msg ~= "look" then
                  local text = string.rep("x", 100000)
                  state.n += 1
                  for _ = 1, 1500 do text:upper() end
                end
                return state, { sheprd.timer(1, "tick") }
              end,
              view = function(state) return require("@sheprd/ui").text("n" .. state.n) end,
            }
            """)
        let workspace = try await settled(component)
        var ran = Duration.zero
        let hears = workspace.ran
        workspace.ran = { cause, took in
            hears?(cause, took)
            if cause.message?["timer"] != nil { ran += took }
        }
        workspace.send(.fields(["msg": .string("look")]), to: Workspace.shell)
        let end = ContinuousClock.now + .seconds(60)
        var longest = Duration.zero
        var quiet = ContinuousClock.now
        while ContinuousClock.now < end, ContinuousClock.now - quiet < .seconds(3) {
            let start = ContinuousClock.now
            let before = ran
            try await Task.sleep(for: .milliseconds(20))
            longest = max(longest, ContinuousClock.now - start)
            if workspace.isAnswering || ran != before { quiet = ContinuousClock.now }
        }
        XCTAssertNil(component.problem, "each run was within its limits")
        XCTAssertGreaterThanOrEqual(ran, ChatComponent.maxUntouched)
        XCTAssertLessThan(ran, ChatComponent.maxUntouched + .seconds(1))
        XCTAssertLessThan(longest, .milliseconds(200), "the main thread waited")
        // It still shows, and a tap lets its timers run again.
        ran = .zero
        workspace.send(.fields(["msg": .string("look")]), to: Workspace.shell)
        try await Task.sleep(for: .seconds(2.5))
        XCTAssertGreaterThan(ran, .zero)
    }

    func testWhatItMayNotDoSaysWhy() async throws {
        let components = ChatComponents()
        let refused = [
            ("return sheprd.mod {", "main.luau"),
            ("while true do end", "endless loop"),
            ("while true do pcall(function() while true do end end) end", "endless loop"),
            ("local t = {} for i = 1, 1e6 do t[i] = string.rep('x', 1000) .. i end", "memory"),
            ("return sheprd.mod { view = function() return { type = 'screen' } end }", "view"),
            ("mod.list = nil", "nil"),
        ]
        for (index, (source, says)) in refused.enumerated() {
            let component = components.component("\(index)", source: source)
            try await settled(component)
            XCTAssertTrue(component.problem?.contains(says) == true, "\(source): \(component.problem ?? "nothing")")
        }
    }

    /// Luau reads nested source on the stack: it must refuse what is too
    /// deep before that runs out.
    func testDeeplyNestedSourceDoesNotCrash() async throws {
        let components = ChatComponents()
        for (open, close) in [("(", ")"), ("{", "}"), ("(function() return ", " end)()"), ("-", ""), ("if a then b else ", ""),
                              ("f(", ")"), ("not ", ""), ("`{", "}`")] {
            for depth in [150, 900, 1100] {
                let source = "return " + String(repeating: open, count: depth) + "1" + String(repeating: close, count: depth)
                let component = components.component("\(open)\(depth)", source: source)
                try await settled(component)
                XCTAssertNotNil(component.problem, "\(open) \(depth)")
            }
        }
        for depth in [150, 900, 1100] {
            let source = String(repeating: "do ", count: depth) + String(repeating: " end", count: depth)
            let component = components.component("do\(depth)", source: source)
            try await settled(component)
            XCTAssertNotNil(component.problem)
        }
    }

    func testOnlySoManyRunHoweverTheyStart() throws {
        let components = ChatComponents()
        let source = try source("nothing")
        let all = (0...ChatComponents.maxRunning).map { components.component("\($0)", source: source) }
        func paused() -> [Int] {
            all.indices.filter { if case .paused = all[$0].state { true } else { false } }
        }
        XCTAssertEqual(paused(), [0], "the first shown made room")
        all[0].restart()
        XCTAssertEqual(paused(), [1], "and so does the next when it runs again")
        all[1].restart()
        XCTAssertEqual(paused(), [2])
    }

    func testAComponentGoesWithItsMessage() async throws {
        let components = ChatComponents()
        let gone = components.component("md/1/0", source: ticking)
        let kept = components.component("md/2/0", source: ticking)
        let workspace = try await settled(gone)
        try await settled(kept)
        workspace.send(.fields(["msg": .string("go")]), to: Workspace.shell)
        components.retain { $0 == "md/2/0" }
        guard case .paused = gone.state else { return XCTFail("still running") }
        XCTAssertTrue(components.component("md/2/0", source: ticking) === kept)
        XCTAssertFalse(components.component("md/1/0", source: ticking) === gone)
        try await Task.sleep(for: .seconds(1.3))
        XCTAssertEqual(workspace.drawing(of: Workspace.shell).tree?.text, "n0", "its timer went too")
    }

    // MARK: Parts

    /// Its workspace, once it answered everything.
    @discardableResult
    private func settled(_ component: ChatComponent) async throws -> Workspace {
        guard case let .running(workspace) = component.state else { throw CancellationError() }
        let end = ContinuousClock.now + .seconds(15)
        while workspace.isAnswering {
            guard ContinuousClock.now < end else {
                XCTFail("it never answered")
                break
            }
            try await Task.sleep(for: .milliseconds(2))
        }
        return workspace
    }

    private func present(_ json: Any) -> Any? { json is NSNull ? nil : json }

    /// JSON as Luau values, as the kit's answers come back.
    private func value(_ json: Any) -> LuauValue {
        switch json {
        case let number as NSNumber:
            CFGetTypeID(number) == CFBooleanGetTypeID() ? .bool(number.boolValue) : .number(number.doubleValue)
        case let text as String: .string(text)
        case let list as [Any]: .table(array: list.map(value), fields: [:])
        case let fields as [String: Any]: .fields(fields.mapValues(value))
        default: .emptyTable
        }
    }

}
