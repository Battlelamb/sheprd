import Metal
import SheprdTerminal
import XCTest
@testable import SheprdRemote

/// The Labs terminal renderer's views: what VoiceOver finds, selecting past
/// the edge, the cursor's own frames, and glyphs drawn off the main thread.
@MainActor
final class TermRendererTests: XCTestCase {
    private var window: UIWindow?

    override func setUp() async throws {
        try XCTSkipUnless(TermEmulator.isAvailable, "libghostty-vt is not built")
    }

    override func tearDown() async throws {
        window?.isHidden = true
        window = nil
    }

    /// A terminal of 40 by 10 in a window, showing `text`.
    private func host(_ text: String) async throws -> TermScrollHost {
        let emulator = try TermEmulator(columns: 40, rows: 10)
        let host = TermScrollHost(emulator: emulator, fontSize: 12, scale: 2)
        let scene = try XCTUnwrap(UIApplication.shared.connectedScenes.compactMap { $0 as? UIWindowScene }.first)
        let window = UIWindow(windowScene: scene)
        window.frame = CGRect(x: 0, y: 0, width: 320, height: 10 * host.cell.height)
        host.frame = window.bounds
        window.addSubview(host)
        window.isHidden = false
        self.window = window
        emulator.write(Data(text.utf8))
        try await wait { host.terminal.rows.count == 10 && host.bar.visible == 10 }
        host.layoutIfNeeded()
        return host
    }

    private func wait(_ done: () -> Bool) async throws {
        for _ in 0..<400 where !done() { try await Task.sleep(for: .milliseconds(10)) }
        XCTAssertTrue(done())
    }

    private func numbered(_ count: Int) -> String { (0..<count).map { "line \($0)" }.joined(separator: "\r\n") }

    func testAThemeAppliesToWhatIsAlreadyOnScreen() async throws {
        let host = try await host("plain \u{1B}[31mred")
        let theme = TermTheme.named("github-light-default")
        XCTAssertTrue(theme.light)
        host.setTheme(theme)
        host.terminal.emulator.write(Data(" more".utf8))
        try await wait { host.spoken(0) == "plain red more" }
        XCTAssertEqual(host.backgroundColor, UIColor(Tokens.rgb(theme.background)))
        XCTAssertEqual(host.scroller.indicatorStyle, .black)
        let frame = try XCTUnwrap(host.terminal.emulator.frame(force: true))
        XCTAssertEqual(frame.background, TermRGB(hex: theme.background))
    }

    func testVoiceOverReadsTheVisibleRowsAndNothingHidden() async throws {
        let host = try await host("$ login\r\npassword: \u{1B}[8mhunter2\u{1B}[0m\r\n\r\n\u{1B}[8mall hidden\u{1B}[0m\r\ndone")
        let rows = try XCTUnwrap(host.accessibilityElements as? [TermRowElement])
        XCTAssertEqual(rows.count, 10)
        XCTAssertEqual(rows.filter(\.isAccessibilityElement).compactMap(\.accessibilityLabel), ["$ login", "password:", "done"])
        let first = host.frame(ofRow: 0), second = host.frame(ofRow: 1)
        XCTAssertEqual(first.maxY, second.minY, accuracy: 0.01)

        // New output is read through the same elements.
        host.terminal.emulator.write(Data("\u{1B}[H\u{1B}[2Kwelcome".utf8))
        try await wait { rows[0].accessibilityLabel == "welcome" }
        XCTAssertTrue(rows[0] === (host.accessibilityElements?.first as? TermRowElement))

        var taps = 0
        host.onTap = { taps += 1 }
        XCTAssertTrue(rows[0].accessibilityActivate())
        XCTAssertEqual(taps, 1)
    }

    func testVoiceOverScrollsThePhonesHistory() async throws {
        let host = try await host(numbered(100))
        try await wait { host.bar.total == 100 }
        XCTAssertFalse(host.accessibilityScroll(.down), "already on the newest rows")
        XCTAssertTrue(host.accessibilityScroll(.up))
        try await wait { host.spoken(0) == "line 81" }
        XCTAssertTrue(host.accessibilityScroll(.down))
        try await wait { host.spoken(9) == "line 99" }
    }

    func testAHandleHeldAtTheTopScrollsAndKeepsSelecting() async throws {
        let host = try await host(numbered(200))
        try await wait { host.bar.total == 200 }
        let emulator = host.terminal.emulator
        let row = host.cell.height
        // A long press on the last row's word, dragged to the top edge.
        host.press(.began, at: CGPoint(x: 5, y: 9.5 * row))
        XCTAssertEqual(emulator.selection?.start.row, 199)
        host.press(.changed, at: CGPoint(x: 5, y: 2))
        try await wait { (emulator.selection?.start.row ?? 199) < 170 }
        XCTAssertEqual(emulator.selection?.end.row, 199)
        XCTAssertEqual(emulator.selection?.start.row, Int((host.scroller.contentOffset.y + 2) / row))

        // Away from the edge it stops.
        host.press(.changed, at: CGPoint(x: 5, y: 5 * row))
        let stopped = host.scroller.contentOffset.y
        try await Task.sleep(for: .milliseconds(200))
        XCTAssertEqual(host.scroller.contentOffset.y, stopped)
        host.press(.ended, at: CGPoint(x: 5, y: 5 * row))
        XCTAssertNotNil(emulator.selection)
    }

    func testAPressThatStaysAtTheEdgeDoesNotScroll() async throws {
        let host = try await host(numbered(200))
        try await wait { host.bar.total == 200 }
        let before = host.scroller.contentOffset.y
        host.press(.began, at: CGPoint(x: 5, y: 2))
        host.press(.changed, at: CGPoint(x: 6, y: 4))
        try await Task.sleep(for: .milliseconds(200))
        XCTAssertEqual(host.scroller.contentOffset.y, before)
        host.press(.cancelled, at: .zero)
    }

    func testTheCursorBlinksWhileTheDisplayLinkRests() async throws {
        try XCTSkipIf(UIAccessibility.isReduceMotionEnabled, "Reduce Motion keeps the cursor steady")
        // DECSCUSR 1: a blinking block.
        let host = try await host("\u{1B}[1 q$ ")
        let view = host.terminal
        try await wait { view.isResting }
        XCTAssertTrue(view.blink.running)
        let shown = view.blink.shown
        try await wait { view.blink.shown != shown }
        XCTAssertTrue(view.isResting, "a blink must not wake the display link")
        // DECSCUSR 2: a steady one.
        view.emulator.write(Data("\u{1B}[2 q".utf8))
        try await wait { !view.blink.running }
        XCTAssertTrue(view.blink.shown)
        XCTAssertNil(view.blinkTimer)
    }

    func testACursorHiddenGoingToTheBackgroundIsDrawnOnTheWayBack() async throws {
        try XCTSkipIf(UIAccessibility.isReduceMotionEnabled, "Reduce Motion keeps the cursor steady")
        let host = try await host("\u{1B}[1 q$ ")
        let view = host.terminal
        try await wait { view.isResting && !view.blink.shown }
        XCTAssertFalse(view.needsBuild)
        let state = view.sceneState
        view.sceneState = { .background }
        view.blinkAllowedChanged()
        XCTAssertTrue(view.blink.shown)
        XCTAssertFalse(view.blink.running)
        XCTAssertTrue(view.needsBuild, "not drawn in the background")
        XCTAssertTrue(view.isResting)

        view.sceneState = state
        view.blinkAllowedChanged()
        XCTAssertFalse(view.isResting, "a frame is due")
        try await wait { !view.needsBuild }
        XCTAssertTrue(view.blink.running)
    }

    func testAKeyIsTimedOnceItsGlyphShows() async throws {
        let host = try await host("$ ")
        let view = host.terminal
        let key = PaneKey(device: "mac", pane: "timed"), name = TermRecorder.name(key)
        view.measured = (.bytes, name)
        let recorder = TermRecorder.shared
        recorder.record(true)
        recorder.opened(.bytes, key)
        defer {
            recorder.closed(.bytes, key)
            recorder.record(false)
        }
        try await wait { view.isResting }
        recorder.pressed(in: key)
        XCTAssertNotNil(recorder.waiting(in: name))
        // Their first frame leaves gaps, for glyphs still being drawn.
        view.emulator.write(Data("\u{1F680}\u{1F9EA}\u{1F433}\u{1F996}\u{4E2D}\u{6587}\u{D55C}\u{AE00}".utf8))
        try await wait { recorder.waiting(in: name) == nil }
        XCTAssertEqual(view.renderer?.incomplete, [], "timed by a frame with every glyph in it")
        try await wait { recorder.summary?.contains("(1); 0 without an echo") == true }
    }

    func testLettersTheFullAtlasRefusedComeBack() async throws {
        let device = try XCTUnwrap(MTLCreateSystemDefaultDevice())
        let atlas = try XCTUnwrap(TermGlyphAtlas(device: device, metrics: TermCellMetrics(fontSize: 80, scale: 3)))
        func cell(_ scalar: UInt32, _ style: TermCellStyle = []) -> TermGridCell {
            var cell = TermGridCell()
            cell.scalar = scalar
            cell.style = style
            return cell
        }
        // More letters and shapes than the texture holds, twice over.
        let styles: [TermCellStyle] = [[], .bold, .italic, [.bold, .italic]]
        let shapes = (0x2500...0x259F).map { cell(UInt32($0)) }
        let letters = (33...126).flatMap { scalar in styles.map { cell(UInt32(scalar), $0) } }
        for cell in shapes + letters { _ = atlas.slot(for: cell) }
        let refused = letters.filter { atlas.slot(for: $0) == nil }
        XCTAssertGreaterThan(refused.count, 20)
        XCTAssertEqual(atlas.generation, 1, "once for the same content")
        let misses = atlas.misses
        XCTAssertNil(atlas.slot(for: try XCTUnwrap(refused.first)))
        XCTAssertEqual(atlas.misses, misses + 1)

        // New output, a prompt say, shows them.
        atlas.contentChanged()
        for cell in refused.prefix(20) + shapes.prefix(5) { XCTAssertNotNil(atlas.slot(for: cell)) }
    }

    func testGlyphsFromOtherFontsArriveLater() async throws {
        let device = try XCTUnwrap(MTLCreateSystemDefaultDevice())
        let atlas = try XCTUnwrap(TermGlyphAtlas(device: device, metrics: TermCellMetrics(fontSize: 12, scale: 3)))
        func cell(_ scalar: UInt32, wide: Bool = false) -> TermGridCell {
            var cell = TermGridCell()
            cell.scalar = scalar
            cell.width = wide ? .wide : .narrow
            return cell
        }
        XCTAssertNotNil(atlas.slot(for: cell(0x41)), "ASCII is drawn at once")
        XCTAssertNotNil(atlas.slot(for: cell(0x2500)), "and so are lines")
        XCTAssertNil(atlas.slot(for: cell(0x4E2D, wide: true)))
        XCTAssertNil(atlas.slot(for: cell(0x1F680, wide: true)))
        var arrivals = 0
        atlas.onArrival = { arrivals += 1 }
        atlas.fetch()
        try await wait { arrivals > 0 }
        XCTAssertEqual(atlas.slot(for: cell(0x4E2D, wide: true))?.color, false)
        XCTAssertEqual(atlas.slot(for: cell(0x1F680, wide: true))?.color, true)
    }

    func testAScreenWithMoreGlyphsThanTheAtlasHoldsSettles() async throws {
        let device = try XCTUnwrap(MTLCreateSystemDefaultDevice())
        // Large cells: a few hundred fill the texture.
        let atlas = try XCTUnwrap(TermGlyphAtlas(device: device, metrics: TermCellMetrics(fontSize: 28, scale: 3)))
        let cells = (0..<900).map { index in
            var cell = TermGridCell()
            cell.scalar = 0x4E00 + UInt32(index)
            cell.width = .wide
            return cell
        }
        var rounds = 0
        func round() {
            rounds += 1
            for cell in cells { _ = atlas.slot(for: cell) }
            atlas.fetch()
        }
        atlas.onArrival = { round() }
        round()
        var last = -1
        for _ in 0..<60 where last != rounds {
            last = rounds
            try await Task.sleep(for: .milliseconds(500))
        }
        XCTAssertEqual(last, rounds, "it must not draw for ever")
        XCTAssertLessThanOrEqual(atlas.generation, 1)
    }
}
