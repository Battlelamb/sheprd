import CoreGraphics
import Foundation
import SheprdRemoteCore
@testable import SheprdTerminal
import Testing

struct TermPaneSwipeTests {
    private func swipe(_ x: CGFloat, _ width: CGFloat, _ height: CGFloat = 0, previous: Bool = true, next: Bool = true) -> TermPaneSwipe? {
        TermPaneSwipe(from: CGPoint(x: x, y: 300), moved: CGSize(width: width, height: height), window: 400, width: 400, hasPrevious: previous, hasNext: next)
    }

    @Test func onlyASidewaysDragOffTheEdgesStartsOne() {
        #expect(swipe(200, -10)?.step == .next)
        #expect(swipe(200, 10)?.step == .previous)
        #expect(swipe(200, -10, 5) != nil)
        #expect(swipe(200, -10, 5.1) == nil)
        #expect(swipe(200, 0, 0) == nil)
        #expect(swipe(23, 10) == nil && swipe(24, 10) != nil)
        #expect(swipe(377, -10) == nil && swipe(376, -10) != nil)
    }

    @Test func withNoTerminalThatWayTheDragIsLeftAlone() {
        #expect(swipe(200, 10, previous: false) == nil)
        #expect(swipe(200, -10, next: false) == nil)
        #expect(swipe(200, -10, previous: false) != nil)
    }

    @Test func itFollowsTheFingerOnlyItsOwnWay() throws {
        let next = try #require(swipe(200, -10))
        #expect(next.offset(-120) == -120 && next.offset(30) == 0 && next.offset(-900) == -400)
        let previous = try #require(swipe(200, 10))
        #expect(previous.offset(120) == 120 && previous.offset(-30) == 0)
    }

    @Test func pastAQuarterOrAFlingMovesOn() throws {
        let next = try #require(swipe(200, -10))
        #expect(!next.commits(-100, velocity: 0))
        #expect(next.commits(-101, velocity: 0))
        #expect(next.commits(-30, velocity: -500))
        #expect(!next.commits(-30, velocity: -499))
        // Flicked back, or let go on the other side.
        #expect(!next.commits(-200, velocity: 600))
        #expect(!next.commits(50, velocity: 900))
        let previous = try #require(swipe(200, 10))
        #expect(previous.commits(101, velocity: 0) && previous.commits(20, velocity: 700))
    }

    /// An iPad's terminal has a column of the window: distances are its own,
    /// and only the window's edges are kept clear.
    @Test func besideASidebarTheWidthIsTheTerminals() throws {
        let swipe = try #require(TermPaneSwipe(from: CGPoint(x: 380, y: 300), moved: CGSize(width: -10, height: 0), window: 834, width: 450,
                                               hasPrevious: true, hasNext: true))
        #expect(swipe.commits(-113, velocity: 0) && !swipe.commits(-112, velocity: 0))
        #expect(swipe.offset(-900) == -450)
        #expect(TermPaneSwipe(from: CGPoint(x: 820, y: 300), moved: CGSize(width: -10, height: 0), window: 834, width: 450,
                              hasPrevious: true, hasNext: true) == nil)
    }

    private func tabs(_ panes: [[String]]) throws -> [Home.TerminalRow] {
        try panes.enumerated().map { index, panes in
            let list = panes.map { #"{"pane":"\#($0)","focused":false}"# }.joined(separator: ",")
            let json = #"{"tab":"t\#(index)","label":"Tab \#(index)","zoomed":false,"panes":[\#(list)]}"#
            return try JSONDecoder().decode(Home.TerminalRow.self, from: Data(json.utf8))
        }
    }

    @Test func neighborsAreTheTabsPanesThenTheTabsBesideIt() throws {
        let tabs = try tabs([["a"], ["b", "c", "d"], ["e"]])
        let middle = TermPaneNeighbors(of: "c", in: tabs)
        #expect(middle.previous?.pane == "b" && middle.next?.pane == "d")
        #expect(middle.count == 3 && middle.index == 1)
        let last = TermPaneNeighbors(of: "d", in: tabs)
        #expect(last[.next] == .init(pane: "e", title: "Tab 2"))
        #expect(TermPaneNeighbors(of: "e", in: tabs)[.previous] == .init(pane: "d", title: "Tab 1"))
        // Neither end wraps.
        #expect(TermPaneNeighbors(of: "a", in: tabs).previous == nil)
        #expect(TermPaneNeighbors(of: "e", in: tabs).next == nil)
        #expect(TermPaneNeighbors(of: "gone", in: tabs) == TermPaneNeighbors())
    }
}
