import Foundation
@testable import SheprdTerminal
import Testing

/// The recordings the emulator tests and the Labs renderer replay.
enum TermFixtures {
    static func recording(_ name: String) throws -> TermRecording {
        let url = try #require(Bundle.module.url(forResource: "Fixtures/term/\(name)", withExtension: "cast"))
        return try TermRecording(cast: Data(contentsOf: url))
    }
}

/// Reading asciicast recordings, which needs no emulator.
struct TermRecordingTests {
    @Test func readsTheHeaderAndOutput() throws {
        let cast = Data("""
        {"version": 2, "width": 40, "height": 10}
        [0.0, "o", "hi"]
        [0.5, "i", "typed"]
        [1.25, "o", "\\u001b[31mred"]

        """.utf8)
        let recording = try TermRecording(cast: cast)
        #expect(recording.columns == 40)
        #expect(recording.rows == 10)
        #expect(recording.chunks.count == 2)
        #expect(recording.duration == 1.25)
        #expect(recording.bytes == Data("hi\u{1B}[31mred".utf8))
    }

    @Test func refusesAnotherVersion() {
        #expect(throws: TermRecording.Failure.header) {
            try TermRecording(cast: Data(#"{"version": 1, "width": 4, "height": 4}"#.utf8))
        }
    }

    @Test func streamsThePaintThenTheOutputThenTheEnd() async throws {
        let recording = TermRecording(columns: 4, rows: 2, chunks: [
            .init(time: 0, data: Data("a".utf8)), .init(time: 0.01, data: Data("b".utf8)),
        ])
        var events: [TermStreamEvent] = []
        for await event in recording.events(speed: 0) { events.append(event) }
        #expect(events == [.reset(Data("a".utf8)), .bytes(Data("b".utf8)), .ended])
    }

    @Test func fixturesParse() throws {
        for name in ["agent", "top"] {
            let recording = try TermFixtures.recording(name)
            #expect(!recording.chunks.isEmpty)
        }
    }
}

#if canImport(GhosttyVt)
/// The phone's emulator on upstream libghostty-vt, fed recorded output.
struct TermEmulatorTests {
    /// vim's bar for insert mode, or a cursor hidden or set blinking, comes
    /// with no other output.
    @Test func aCursorChangeAloneIsAFrame() throws {
        let emulator = try TermEmulator(columns: 20, rows: 4)
        emulator.write(Data("hi\u{1B}[1 q".utf8))
        let first = try #require(emulator.frame())
        #expect(first.cursor.blinking)
        #expect(emulator.frame() == nil)
        emulator.write(Data("\u{1B}[6 q".utf8))
        let bar = try #require(emulator.frame())
        #expect(bar.cursor.shape == .bar)
        #expect(!bar.cursor.blinking)
        #expect(!bar.full)
        emulator.write(Data("\u{1B}[?25l".utf8))
        #expect(emulator.frame()?.cursor.visible == false)
        #expect(emulator.frame() == nil)
    }

    private func screen(_ emulator: TermEmulator) throws -> [TermGridRow] {
        let frame = try #require(emulator.frame(force: true))
        return (0..<frame.rows).map { frame.changed[$0] ?? TermGridRow(cells: []) }
    }

    @Test func writesTextAndReadsItBack() throws {
        let emulator = try TermEmulator(columns: 20, rows: 4)
        emulator.write(Data("hello\r\nworld".utf8))
        let rows = try screen(emulator)
        #expect(rows[0].text.hasPrefix("hello "))
        #expect(rows[1].text.hasPrefix("world"))
        #expect(rows[0].cells.count == 20)
        let frame = try #require(emulator.frame(force: true))
        #expect(frame.cursor.row == 1)
        #expect(frame.cursor.column == 5)
    }

    @Test func resolvesColorsAndStyles() throws {
        let emulator = try TermEmulator(columns: 20, rows: 2)
        emulator.write(Data("\u{1B}[1;31mR\u{1B}[0m\u{1B}[48;2;10;20;30mB\u{1B}[0m\u{1B}[4:3;3mU\u{1B}[0m".utf8))
        let row = try screen(emulator)[0]
        #expect(row.cells[0].style.contains(.bold))
        #expect(row.cells[0].foreground != nil)
        #expect(row.cells[1].background == TermRGB(10, 20, 30))
        #expect(row.cells[2].underline == .curly)
        #expect(row.cells[2].style.contains(.italic))
        #expect(row.cells[3].foreground == nil)
    }

    @Test func wideCharactersTakeTwoCells() throws {
        let emulator = try TermEmulator(columns: 10, rows: 2)
        emulator.write(Data("日a🚀".utf8))
        let row = try screen(emulator)[0]
        #expect(row.cells[0].text == "日")
        #expect(row.cells[0].width == .wide)
        #expect(row.cells[1].width == .spacerTail)
        #expect(row.cells[2].text == "a")
        #expect(row.cells[3].text == "🚀")
        #expect(row.cells[3].width == .wide)
        #expect(row.text.hasPrefix("日a🚀"))
    }

    @Test func onlyChangedRowsComeBack() throws {
        let emulator = try TermEmulator(columns: 10, rows: 5)
        emulator.write(Data("one\r\ntwo\r\nthree".utf8))
        _ = emulator.frame()
        #expect(emulator.frame() == nil)
        emulator.write(Data("\u{1B}[2;1Hxx".utf8))
        let frame = try #require(emulator.frame())
        #expect(!frame.full)
        #expect(frame.changed.keys.contains(1))
        #expect(!frame.changed.keys.contains(3))
        #expect(frame.changed[1]?.text.hasPrefix("xxo") == true)
    }

    @Test func historyScrollsSmoothlyByRow() throws {
        let emulator = try TermEmulator(columns: 20, rows: 5)
        emulator.write(TermRecording.flood(lines: 100, columns: 20).bytes)
        let bar = emulator.scrollbar
        #expect(bar.visible == 5)
        #expect(bar.total >= 100)
        #expect(bar.atBottom)
        emulator.scroll(toRow: 10)
        let scrolled = emulator.scrollbar
        #expect(scrolled.offset == 10)
        #expect(!scrolled.atBottom)
        let rows = try screen(emulator)
        #expect(rows[0].text.contains("10 "))
        // The row just below the viewport, which smooth scrolling shows
        // partly, comes from the history too.
        let below = try #require(emulator.row(atScreenRow: 15))
        #expect(below.text.contains("15 "))
        // Selection points count rows as the scrollbar does, which the
        // scroll view's content coordinates rely on.
        let line = TermScreenSelection(start: .init(row: 10, column: 0), end: .init(row: 10, column: 19))
        #expect(emulator.text(line)?.contains("10 ") == true)
        emulator.scrollToBottom()
        #expect(emulator.scrollbar.atBottom)
    }

    @Test func keepsTenThousandLinesOfHistory() throws {
        let emulator = try TermEmulator(columns: 60, rows: 24)
        emulator.write(TermRecording.flood(lines: 10_000, columns: 60).bytes)
        #expect(emulator.scrollbar.total >= 10_000)
        emulator.scroll(toRow: 0)
        let first = TermScreenSelection(start: .init(row: 0, column: 0), end: .init(row: 0, column: 59))
        let top = emulator.text(first) ?? ""
        #expect(top.hasPrefix("     0 ") || top.hasPrefix("     1 "), "\(top)")
    }

    @Test func outputKeepsAScrolledViewportStill() throws {
        let emulator = try TermEmulator(columns: 20, rows: 5)
        emulator.write(TermRecording.flood(lines: 50, columns: 20).bytes)
        emulator.scroll(toRow: 5)
        emulator.write(Data("more\r\nand more\r\n".utf8))
        #expect(emulator.scrollbar.offset == 5)
    }

    @Test func resetForgetsTheScreen() throws {
        let emulator = try TermEmulator(columns: 10, rows: 3)
        emulator.write(Data("old".utf8))
        emulator.apply(.reset(Data("new".utf8)))
        let rows = try screen(emulator)
        #expect(rows[0].text.hasPrefix("new"))
        #expect(emulator.apply(.ended) == false)
    }

    @Test func consumesAStreamOffTheMainThread() async throws {
        let recording = try TermFixtures.recording("agent")
        let emulator = try TermEmulator(columns: recording.columns, rows: recording.rows)
        await emulator.consume(recording.events(speed: 0))
        let screen = try screen(emulator).map(\.text).joined(separator: "\n")
        #expect(screen.contains("日本語"))
        #expect(screen.contains("thanks"))
        // The spinner redrew one line in place and was then erased.
        #expect(!screen.contains("Thinking"))
        // The welcome box scrolled up into the history.
        #expect(!screen.contains("Welcome to the agent demo"))
        let history = try #require(emulator.text(emulator.everything()))
        #expect(history.contains("Welcome to the agent demo"))
    }

    @Test func aProcessMonitorLeavesTheAlternateScreen() throws {
        let recording = try TermFixtures.recording("top")
        let emulator = try TermEmulator(columns: recording.columns, rows: recording.rows)
        // All but the last chunk: still in the alternate screen.
        for chunk in recording.chunks.dropLast() { emulator.write(chunk.data) }
        var rows = try screen(emulator)
        #expect(rows[8].text.contains("PID USER"))
        // Full-width background rows reach the last column.
        let highlighted = rows[11]
        #expect(highlighted.cells.last?.background == TermRGB(40, 70, 120))
        #expect(emulator.frame(force: true)?.cursor.visible == false)
        emulator.write(try #require(recording.chunks.last).data)
        rows = try screen(emulator)
        #expect(!rows.contains { $0.text.contains("PID USER") })
    }

    @Test func synchronizedOutputShowsOnlyFinishedFrames() throws {
        let emulator = try TermEmulator(columns: 10, rows: 2)
        emulator.write(Data("before".utf8))
        _ = emulator.frame()
        emulator.write(Data("\u{1B}[?2026h\r\u{1B}[2Khalf".utf8))
        // Held: the frame still shows what was there when the hold began.
        let held = try screen(emulator)
        #expect(held[0].text.hasPrefix("before"))
        #expect(emulator.isHolding)
        emulator.write(Data(" done\u{1B}[?2026l".utf8))
        let done = try screen(emulator)
        #expect(done[0].text.hasPrefix("half done"))
        #expect(!emulator.isHolding)
    }

    @Test func aHoldNobodyEndsIsReleasedByTheLimit() async throws {
        let emulator = try TermEmulator(columns: 10, rows: 2)
        emulator.write(Data("before".utf8))
        _ = emulator.frame()
        emulator.write(Data("\u{1B}[?2026h\r\u{1B}[2Khalf".utf8))
        #expect(emulator.isHolding)
        try await Task.sleep(for: .seconds(TermEmulator.holdLimit + 0.1))
        let released = try screen(emulator)
        #expect(released[0].text.hasPrefix("half"))
        #expect(!emulator.isHolding)
    }

    @Test func selectsAWordAndCopiesIt() throws {
        let emulator = try TermEmulator(columns: 30, rows: 3)
        emulator.write(Data("git status --short\r\nnext line".utf8))
        let word = try #require(emulator.word(at: TermScreenPoint(row: 0, column: 5)))
        #expect(word.start == TermScreenPoint(row: 0, column: 4))
        #expect(word.end == TermScreenPoint(row: 0, column: 9))
        #expect(emulator.text(word) == "status")
        emulator.select(word)
        #expect(emulator.selection == word)
        let row = try screen(emulator)[0]
        #expect(row.selected == 4...9)
        emulator.select(nil)
        #expect(emulator.selection == nil)
    }

    @Test func copiesAcrossLines() throws {
        let emulator = try TermEmulator(columns: 30, rows: 3)
        emulator.write(Data("first line\r\nsecond line".utf8))
        let both = TermScreenSelection(start: TermScreenPoint(row: 0, column: 6), end: TermScreenPoint(row: 1, column: 5))
        #expect(emulator.text(both) == "line\nsecond")
        let all = try #require(emulator.everything())
        #expect(emulator.text(all)?.contains("second line") == true)
    }

    @Test func resizesToThePaneSize() throws {
        let emulator = try TermEmulator(columns: 20, rows: 5)
        emulator.resize(columns: 40, rows: 10, cellWidth: 8, cellHeight: 16)
        #expect(emulator.columns == 40)
        #expect(emulator.rows == 10)
        let frame = try #require(emulator.frame(force: true))
        #expect(frame.columns == 40)
        #expect(frame.changed.count == 10)
    }

    @Test func swipesGoToTheComputerOnTheAlternateScreenOrWithMouseReports() throws {
        let emulator = try TermEmulator(columns: 20, rows: 5)
        #expect(emulator.scrollRoute == .local)
        emulator.write(Data("\u{1B}[?1049h".utf8))
        #expect(emulator.scrollRoute == .remote)
        emulator.write(Data("\u{1B}[?1049l".utf8))
        #expect(emulator.scrollRoute == .local)
        emulator.write(Data("\u{1B}[?1000h".utf8))
        #expect(emulator.scrollRoute == .remote)
        // A paint resets the modes with the screen.
        emulator.apply(.reset(Data("prompt$ ".utf8)))
        #expect(emulator.scrollRoute == .local)
    }

    @Test func tellsTheViewWhenOutputCame() throws {
        let emulator = try TermEmulator(columns: 10, rows: 2)
        let count = Counter()
        emulator.onChange = { count.bump() }
        emulator.write(Data("x".utf8))
        emulator.apply(.reset(Data()))
        #expect(count.value == 2)
    }
}

private final class Counter: @unchecked Sendable {
    private let lock = NSLock()
    private var count = 0
    var value: Int { lock.withLock { count } }
    func bump() { lock.withLock { count += 1 } }
}
#else
struct TermEmulatorTests {
    @Test func isUnavailableWithoutTheFramework() {
        #expect(!TermEmulator.isAvailable)
        #expect(throws: TermEmulatorError.unavailable) { try TermEmulator(columns: 10, rows: 2) }
    }
}
#endif
