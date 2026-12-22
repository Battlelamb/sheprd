import CoreGraphics
@testable import SheprdTerminal
import Testing

/// When the cursor blinks, and that nothing runs when it does not.
struct TermCursorBlinkTests {
    private func cursor(_ column: Int?, blinking: Bool = true, visible: Bool = true) -> TermCursor {
        TermCursor(row: column.map { _ in 0 }, column: column, visible: visible, blinking: blinking)
    }

    @Test func blinksAndStartsOverWhenItMoves() {
        var blink = TermCursorBlink()
        #expect(blink.follow(cursor(1)) == .start)
        blink.flip()
        #expect(!blink.shown)
        // Output elsewhere: the blink goes on.
        #expect(blink.follow(cursor(1)) == .none)
        #expect(!blink.shown)
        #expect(blink.follow(cursor(2)) == .start)
        #expect(blink.shown)
    }

    @Test func steadyHiddenAndScrolledAwayCursorsNeedNoTimer() {
        for still in [cursor(1, blinking: false), cursor(1, visible: false), cursor(nil)] {
            var blink = TermCursorBlink()
            #expect(blink.follow(still) == .none)
            _ = blink.follow(cursor(1))
            blink.flip()
            #expect(blink.follow(still) == .stop)
            #expect(blink.shown)
            blink.flip()
            #expect(blink.shown)
        }
    }

    @Test func reduceMotionKeepsItSteady() {
        var blink = TermCursorBlink()
        #expect(blink.allow(false) == .none)
        #expect(blink.follow(cursor(1)) == .none)
        #expect(blink.follow(cursor(2)) == .none)
        #expect(blink.allow(true) == .start)
        blink.flip()
        #expect(blink.allow(false) == .stop)
        #expect(blink.shown)
    }
}

/// Selecting past the edge scrolls the history.
struct TermEdgeScrollTests {
    private let edges = TermEdgeScroll(height: 600, line: 15)

    @Test func onlyTheEdgesScroll() {
        #expect(edges.edge == 36)
        #expect(edges.speed(at: 300) == 0)
        #expect(edges.speed(at: 36) == 0)
        #expect(edges.speed(at: 564) == 0)
        #expect(edges.speed(at: 20) < 0)
        #expect(edges.speed(at: 580) > 0)
    }

    @Test func fasterTowardTheEndAndNoFasterPastIt() {
        #expect(edges.speed(at: 5) < edges.speed(at: 30))
        #expect(edges.speed(at: 0) == -TermEdgeScroll.fastest * 15)
        #expect(edges.speed(at: -500) == edges.speed(at: 0))
        #expect(edges.speed(at: 600) == TermEdgeScroll.fastest * 15)
        #expect(edges.speed(at: 5000) == edges.speed(at: 600))
    }

    @Test func aShortViewKeepsRoomToSelect() {
        let short = TermEdgeScroll(height: 60, line: 15)
        #expect(short.edge == 15)
        #expect(short.speed(at: 30) == 0)
        #expect(TermEdgeScroll(height: 0, line: 15).speed(at: 0) == 0)
    }

    @Test func staysInTheHistory() {
        #expect(edges.offset(from: 5, at: 0, after: 1, last: 900) == 0)
        #expect(edges.offset(from: 899, at: 600, after: 0.1, last: 900) == 900)
        #expect(edges.offset(from: 400, at: 300, after: 0.1, last: 900) == 400)
        // A stall does not jump: at most a tenth of a second's worth.
        #expect(edges.offset(from: 0, at: 600, after: 60, last: 100_000) == TermEdgeScroll.fastest * 15 / 10)
        #expect(edges.offset(from: 0, at: 600, after: 0.1, last: -20) == 0)
    }
}

/// What VoiceOver reads of a row.
struct TermRowSpeechTests {
    private func row(_ text: String, style: TermCellStyle = []) -> [TermGridCell] {
        text.unicodeScalars.map {
            var cell = TermGridCell()
            cell.scalar = $0 == " " ? 0 : $0.value
            cell.style = style
            return cell
        }
    }

    @Test func readsTheTextAndNeverWhatIsHidden() {
        let cells = row("password: ") + row("hunter2", style: .invisible) + row(" ok")
        let spoken = TermGridRow(cells: cells).spoken
        #expect(spoken?.contains("hunter2") == false)
        #expect(spoken?.hasPrefix("password:") == true)
        #expect(spoken?.hasSuffix("ok") == true)
        #expect(TermGridRow(cells: row("secret", style: [.invisible, .bold])).spoken == nil)
    }

    @Test func blankAndDrawnRowsAreNotRead() {
        #expect(TermGridRow(cells: []).spoken == nil)
        #expect(TermGridRow(cells: row("    ")).spoken == nil)
        #expect(TermGridRow(cells: row("╭────╮")).spoken == nil)
        #expect(TermGridRow(cells: row("│ hi │")).spoken == "hi")
        #expect(TermGridRow(cells: row("\u{E0B0} main")).spoken == "main")
    }

    @Test func aWideCharacterIsReadOnce() {
        var wide = TermGridCell()
        wide.scalar = 0x4E2D
        wide.width = .wide
        var tail = TermGridCell()
        tail.width = .spacerTail
        #expect(TermGridRow(cells: [wide, tail] + row("a")).spoken == "中a")
    }
}

/// The loupe follows the end the finger holds, also once the ends crossed.
struct TermHandleEndTests {
    @Test func theHeldEndSwapsWhenTheEndsCross() throws {
        let cell = CGSize(width: 10, height: 20)
        let word = TermSelection(anchor: .init(row: 2, column: 3), head: .init(row: 2, column: 8))
        let handles = TermHandles(word, cell: cell)
        let bar = handles.bar(.end)
        let held = try #require(TermHandleDrag(handles, at: CGPoint(x: bar.midX, y: bar.midY)))
        #expect(held.end(in: word) == .end)
        #expect(held.end(in: TermSelection(anchor: held.fixed, head: .init(row: 1, column: 0))) == .start)
        #expect(held.end(in: TermSelection(anchor: held.fixed, head: .init(row: 5, column: 0))) == .end)
    }
}
