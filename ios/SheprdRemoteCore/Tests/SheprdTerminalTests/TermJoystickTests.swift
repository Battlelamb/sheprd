import CoreGraphics
@testable import SheprdTerminal
import Testing

struct TermJoystickTests {
    private let start = ContinuousClock.now
    private func at(_ ms: Int) -> ContinuousClock.Instant { start.advanced(by: .milliseconds(ms)) }

    @Test func aTapOrAShortDragSendsNothing() {
        var stick = TermJoystick()
        #expect(did(stick.arrow(at: at(0), unsent: 0) == nil))
        #expect(did(!stick.move(to: CGSize(width: 7.9, height: -7.9))))
        #expect(stick.direction == nil && stick.due(at: at(0)) == nil)
    }

    @Test func theLargerAxisPicksTheArrow() {
        let moves: [(CGSize, TermJoystick.Direction)] = [
            (CGSize(width: 20, height: 5), .right), (CGSize(width: -20, height: 5), .left),
            (CGSize(width: 5, height: -20), .up), (CGSize(width: 5, height: 20), .down),
        ]
        for (move, direction) in moves {
            var stick = TermJoystick()
            #expect(did(stick.move(to: move)))
            #expect(did(stick.arrow(at: at(0), unsent: 0) == direction))
        }
    }

    @Test func furtherRepeatsFasterDownToALimit() {
        var stick = TermJoystick()
        for (travel, ms) in [(8.0, 196), (20, 160), (50, 70), (60, 40), (500, 40)] {
            _ = stick.move(to: CGSize(width: travel, height: 0))
            #expect(stick.interval == .milliseconds(ms))
        }
    }

    @Test func arrowsComeAtTheInterval() {
        var stick = TermJoystick()
        _ = stick.move(to: CGSize(width: 0, height: 20))
        #expect(did(stick.arrow(at: at(0), unsent: 0) == .down))
        #expect(did(stick.arrow(at: at(159), unsent: 0) == nil))
        #expect(did(stick.arrow(at: at(160), unsent: 0) == .down))
        // Moving further shortens the wait already running.
        _ = stick.move(to: CGSize(width: 0, height: 60))
        #expect(did(stick.arrow(at: at(200), unsent: 0) == .down))
    }

    @Test func comingBackPausesAndGoingOnResumes() {
        var stick = TermJoystick()
        #expect(did(stick.move(to: CGSize(width: 30, height: 0))))
        #expect(did(stick.arrow(at: at(0), unsent: 0) == .right))
        #expect(did(!stick.move(to: CGSize(width: 3, height: 0))))
        #expect(did(stick.arrow(at: at(1000), unsent: 0) == nil))
        // The same way again is no change to feel.
        #expect(did(!stick.move(to: CGSize(width: 30, height: 0))))
        #expect(did(stick.arrow(at: at(1001), unsent: 0) == .right))
    }

    @Test func aTurnSendsAtOnceButNeverFasterThanTheFastest() {
        var stick = TermJoystick()
        _ = stick.move(to: CGSize(width: 10, height: 0))
        #expect(did(stick.arrow(at: at(0), unsent: 0) == .right))
        #expect(did(stick.move(to: CGSize(width: 0, height: 10))))
        #expect(did(stick.arrow(at: at(39), unsent: 0) == nil))
        #expect(did(stick.arrow(at: at(40), unsent: 0) == .down))
        #expect(did(stick.arrow(at: at(80), unsent: 0) == nil))
    }

    @Test func aBacklogStopsItAndLettingGoEndsIt() {
        var stick = TermJoystick()
        _ = stick.move(to: CGSize(width: 10, height: 0))
        #expect(did(stick.arrow(at: at(0), unsent: 65) == nil))
        #expect(did(stick.arrow(at: at(0), unsent: 64) == .right))
        stick.end()
        #expect(did(stick.direction == nil && stick.arrow(at: at(5000), unsent: 0) == nil))
    }
}
