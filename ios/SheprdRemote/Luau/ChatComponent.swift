import Foundation
import MoonKit
import Observation
import SheprdRemoteCore
import UIKit

/// A chat's Luau components: what its agent shows with `show`, each a
/// `sheprd.mod { init, update, view }` run in a sandbox of its own and drawn
/// with MoonUI. The desktop runs the same source
/// (`crates/sheprd-gpui/src/chat/widgets/luau.rs`).
///
/// A component is the agent's, so it is untrusted: it sees nothing of the
/// app, has no files or network, and only a tap lets it put a result in the
/// message box, for the person to send. It runs on MoonKit's thread for
/// background programs, never the main one, and its timers only run while
/// the chat shows, for so long between taps.
@MainActor
@Observable
final class ChatComponents {
    /// Components running at once; the one shown longest ago makes room.
    static let maxRunning = 16

    /// What components sent, as text, until the composer takes it.
    private(set) var results: [String] = []
    @ObservationIgnored private var components: [String: ChatComponent] = [:]
    /// Row ids, the one shown last at the end.
    @ObservationIgnored private var shown: [String] = []

    /// Whether the chat is on screen, in an app in use; timers wait until it is.
    var onScreen = true {
        didSet { if onScreen, !oldValue { components.values.forEach { $0.fireLate() } } }
    }

    nonisolated init() {}

    /// The component the row `id` shows, started first when `source` is new
    /// there.
    func component(_ id: String, source: String) -> ChatComponent {
        shown.removeAll { $0 == id }
        shown.append(id)
        if let component = components[id], component.source == source { return component }
        let component = ChatComponent(
            source: source,
            sent: { [weak self] in self?.results.append($0) },
            onScreen: { [weak self] in self?.onScreen ?? false },
            restart: { [weak self] in self?.restart(id) }
        )
        components[id]?.pause()
        components[id] = component
        component.start()
        makeRoom()
        return component
    }

    /// Gives up the results waiting, to put in the message box.
    func takeResults() -> [String] {
        defer { results = [] }
        return results
    }

    /// Runs the component at `id` again from the start, making room for it.
    private func restart(_ id: String) {
        guard let component = components[id] else { return }
        shown.removeAll { $0 == id }
        shown.append(id)
        component.start()
        makeRoom()
    }

    var isEmpty: Bool { components.isEmpty }

    /// Drops the components whose messages the chat no longer holds. One
    /// that is only filtered or scrolled away is still held.
    func retain(_ held: (String) -> Bool) {
        for (id, component) in components where !held(id) {
            component.pause()
            components[id] = nil
            shown.removeAll { $0 == id }
        }
    }

    private func makeRoom() {
        let running = shown.compactMap { components[$0] }.filter(\.holdsPlace)
        for component in running.dropLast(Self.maxRunning) { component.pause() }
    }
}

/// One component of a chat.
@MainActor
@Observable
final class ChatComponent {
    enum State {
        /// Before its first view.
        case starting
        case running(Workspace)
        /// Unloaded to make room for others; it runs again from the start.
        case paused
    }

    let source: String
    private(set) var state = State.starting
    /// The person asked for its source rather than its view.
    var showsCode = false

    /// Runs it again from the start, after a pause or a problem.
    @ObservationIgnored let restart: () -> Void
    @ObservationIgnored private let sent: (String) -> Void
    @ObservationIgnored private let onScreen: () -> Bool
    /// The one timer it may have.
    @ObservationIgnored private var waiting: Task<Void, Never>?
    /// What its timer says, once that fired with the chat off screen.
    @ObservationIgnored private var late: LuauValue??
    /// How long it has run since the last tap.
    @ObservationIgnored private var untouched = Duration.zero
    /// The last message that put a result in the message box.
    @ObservationIgnored private var lastSent: Int?
    /// Opens a page a tap asked for.
    @ObservationIgnored var open: (URL) -> Void = { _ in }

    fileprivate init(
        source: String, sent: @escaping (String) -> Void,
        onScreen: @escaping () -> Bool, restart: @escaping () -> Void
    ) {
        self.source = source
        self.sent = sent
        self.onScreen = onScreen
        self.restart = restart
    }

    isolated deinit { waiting?.cancel() }

    fileprivate var holdsPlace: Bool {
        if case .paused = state { false } else { true }
    }

    /// Why it does not draw, for a person and the agent to read.
    var problem: String? {
        guard case let .running(workspace) = state else { return nil }
        return workspace.problem(of: Workspace.shell)?.message
    }

    /// Runs it from the start.
    fileprivate func start() {
        stop()
        guard let dialect = Self.dialect else {
            state = .paused
            return
        }
        let workspace = Workspace(program: source, style: Self.style, dialect: dialect, limits: Self.limits, background: true)
        workspace.answer = { [weak self, unowned workspace] what, message, _ in
            self?.answer(what, message, to: workspace.cause) ?? false
        }
        workspace.ran = { [weak self] cause, took in
            guard let self else { return }
            untouched = Self.tapped(cause) ? .zero : untouched + took
        }
        workspace.reload()
        state = .running(workspace)
    }

    fileprivate func pause() {
        stop()
        state = .paused
    }

    private func stop() {
        waiting?.cancel()
        waiting = nil
        late = nil
        untouched = .zero
        lastSent = nil
        if case let .running(workspace) = state { workspace.stop() }
    }

    /// Whether a tap, rather than a timer or its start, made it run. Only
    /// `timerFired` marks a message so: MoonUI makes the others itself.
    private static func tapped(_ cause: Workspace.Cause) -> Bool {
        cause.message.map { $0["timer"] == nil } ?? false
    }

    private func answer(_ what: String, _ message: LuauValue, to cause: Workspace.Cause) -> Bool {
        switch what {
        case "send":
            // Only a tap sends, so a timer cannot fill the message box. One
            // result per tap: a newer one would only bury it.
            if Self.tapped(cause), lastSent != cause.number {
                lastSent = cause.number
                sent(ComponentFence.sent(summary: message["summary"]?.string ?? "", json: message["data"].flatMap(Self.json)))
            }
        case "timer":
            guard waiting == nil, late == nil, let after = message["after"]?.number, after.isFinite else { break }
            let msg = message["msg"]
            waiting = Task { [weak self] in
                guard (try? await Task.sleep(for: .seconds(min(max(after, 1), 86_400)))) != nil else { return }
                self?.timerFired(msg)
            }
        case "open":
            guard Self.tapped(cause), let text = message["url"]?.string, text.utf8.count <= 2048,
                  let url = URL(string: text), url.scheme?.lowercased() == "https", url.host() != nil
            else { break }
            open(url)
        default:
            return false
        }
        return true
    }

    private func timerFired(_ msg: LuauValue?) {
        waiting = nil
        guard case let .running(workspace) = state, problem == nil else { return }
        guard onScreen() else {
            late = .some(msg)
            return
        }
        // It keeps what it drew; a tap lets its timers run again.
        guard untouched < Self.maxUntouched else { return }
        var event: [String: LuauValue] = ["timer": .bool(true)]
        event["msg"] = msg
        workspace.send(.fields(event), to: Workspace.shell)
    }

    /// Fires the timer that came due while the chat was off screen.
    fileprivate func fireLate() {
        guard let msg = late else { return }
        late = nil
        timerFired(msg)
    }

    // MARK: What every component runs with

    /// How long its timers may keep it running, all together, before it
    /// needs a tap: each run is bounded, but every one can set another off.
    static let maxUntouched = Duration.seconds(5)

    /// Tighter than the app's own screens, as the desktop holds these
    /// tighter than mods a person installed.
    private static var limits: Limits {
        var limits = Limits()
        limits.budget = 400_000
        // All components take turns on one thread.
        limits.seconds = 1
        limits.memory = 4 * 1024 * 1024
        return limits
    }

    /// `design/components/kit.luau`, which gives a component `sheprd` and
    /// `@sheprd/ui` and checks what it draws, then the part that draws it
    /// with MoonUI.
    static let dialect: Dialect? = {
        guard let kit = chunk("kit"), let moonui = chunk("Luau/chat/moonui") else { return nil }
        return Dialect([kit, moonui])
    }()

    private static func chunk(_ name: String) -> Dialect.Chunk? {
        Bundle.main.url(forResource: name, withExtension: "luau")
            .flatMap { try? String(contentsOf: $0, encoding: .utf8) }
            .map { Dialect.Chunk(name: "\(name).luau", source: $0) }
    }

    /// The tones a component colors with, from the app's tokens.
    private static let style: String = {
        let tones: [(String, UIColor)] = [
            ("accent", .tintColor),
            ("success", UIColor(Tokens.ToneInk.ready)),
            ("warning", UIColor(Tokens.ToneInk.waiting)),
            ("danger", UIColor(Tokens.ToneInk.attention)),
            ("attention", UIColor(Tokens.ToneInk.held)),
        ]
        let colors = tones.map { name, color in
            "\(name) = { light = \"\(hex(color, .light))\", dark = \"\(hex(color, .dark))\" }"
        }
        return "return { colors = { \(colors.joined(separator: ", ")) } }"
    }()

    private static func hex(_ color: UIColor, _ appearance: UIUserInterfaceStyle) -> String {
        var (red, green, blue, alpha) = (CGFloat.zero, CGFloat.zero, CGFloat.zero, CGFloat.zero)
        color.resolvedColor(with: UITraitCollection(userInterfaceStyle: appearance))
            .getRed(&red, green: &green, blue: &blue, alpha: &alpha)
        let byte = { (part: CGFloat) in Int((min(max(part, 0), 1) * 255).rounded()) }
        return String(format: "#%02X%02X%02X", byte(red), byte(green), byte(blue))
    }

    /// A result's data as JSON, its keys in order.
    private static func json(_ value: LuauValue) -> String? {
        func object(_ value: LuauValue) -> Any {
            switch value {
            case let .bool(on): on
            case let .number(number): LuauValue.integer(number).map { $0 as Any } ?? (number.isFinite ? number : NSNull())
            case let .string(text): text
            case let .table(array, fields): fields.isEmpty ? array.map(object) : fields.mapValues(object)
            }
        }
        return (try? JSONSerialization.data(
            withJSONObject: object(value), options: [.fragmentsAllowed, .sortedKeys, .withoutEscapingSlashes]
        )).map { String(decoding: $0, as: UTF8.self) }
    }
}
