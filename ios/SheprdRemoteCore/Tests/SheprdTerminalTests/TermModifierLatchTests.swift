import SheprdRemoteCore
@testable import SheprdTerminal
import Testing

struct TermModifierLatchTests {
    private let start = ContinuousClock.now
    private func at(_ ms: Int) -> ContinuousClock.Instant { start.advanced(by: .milliseconds(ms)) }

    @Test func aTapHoldsForOneKey() {
        var latch = TermModifierLatch()
        latch.tap(.ctrl, at: at(0))
        #expect(latch.active == .ctrl && latch.locked.isEmpty)
        latch.keyPressed()
        #expect(latch.active.isEmpty)
    }

    @Test func aSecondTapInTimeLocksUntilTappedAgain() {
        for modifier in [TermInput.Modifiers.ctrl, .alt] {
            var latch = TermModifierLatch()
            latch.tap(modifier, at: at(0))
            latch.tap(modifier, at: at(350))
            #expect(latch.locked == modifier)
            for _ in 0..<50 { latch.keyPressed() }
            #expect(latch.active == modifier && latch.afterKey == modifier)
            // At once too: only the second tap locks.
            latch.tap(modifier, at: at(400))
            #expect(latch.active.isEmpty && latch.locked.isEmpty)
        }
    }

    @Test func aLateSecondTapReleases() {
        var latch = TermModifierLatch()
        latch.tap(.alt, at: at(0))
        latch.tap(.alt, at: at(351))
        #expect(latch.active.isEmpty && latch.locked.isEmpty)
    }

    @Test func aTapAfterTheKeyTookItHoldsAgain() {
        var latch = TermModifierLatch()
        latch.tap(.ctrl, at: at(0))
        latch.keyPressed()
        latch.tap(.ctrl, at: at(200))
        #expect(latch.active == .ctrl && latch.locked.isEmpty)
    }

    @Test func shiftLatchesAsBeforeAndNeverLocks() {
        var latch = TermModifierLatch()
        latch.tap(.shift, at: at(0))
        latch.keyPressed()
        #expect(latch.active == .shift)
        latch.tap(.shift, at: at(100))
        #expect(latch.active.isEmpty && latch.locked.isEmpty)
    }

    @Test func leavingEndsTheLock() {
        var latch = TermModifierLatch()
        latch.tap(.ctrl, at: at(0))
        latch.tap(.ctrl, at: at(100))
        latch.tap(.shift, at: at(200))
        latch.leave()
        #expect(latch.active == .shift && latch.locked.isEmpty)
    }

    @Test func aLockAppliesToEveryCharacterAndAHoldToTheFirst() {
        var latch = TermModifierLatch()
        latch.tap(.ctrl, at: at(0))
        #expect(latch.sends(for: "ab") == [.keys(["ctrl+a", "b"])])
        latch.tap(.ctrl, at: at(100))
        #expect(latch.sends(for: "ab") == [.keys(["ctrl+a", "ctrl+b"])])
        latch.tap(.alt, at: at(200))
        #expect(latch.sends(for: "ab") == [.keys(["ctrl+alt+a", "ctrl+b"])])
        #expect(latch.sends(for: String(repeating: "a", count: 65)).count == 2)
        #expect(TermModifierLatch().sends(for: "ab") == TermInput.sends(for: "ab"))
    }
}
