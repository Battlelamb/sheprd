@testable import SheprdTerminal
import Testing

/// The spike's measurements, which only count and time.
struct TermMeasurementsTests {
    @Test func percentilesOfAKnownSpread() throws {
        var histogram = TermHistogram()
        #expect(histogram.percentile(0.5) == nil)
        for value in 1...100 { histogram.record(Double(value)) }
        histogram.record(.nan)
        histogram.record(-1)
        #expect(histogram.count == 100)
        #expect(abs(try #require(histogram.percentile(0.5)) - 50) < 0.2)
        #expect(abs(try #require(histogram.percentile(0.95)) - 95) < 0.2)
        #expect(histogram.percentile(1) == 100)
        histogram.record(5000)
        #expect(histogram.worst == 5000)
        #expect(abs(try #require(histogram.percentile(0.5)) - 51) < 0.2)
    }

    @Test func aKeyIsTimedOnceUntilItsEcho() {
        var all = TermMeasurements(started: 0)
        all.pressed(in: "a", at: 1)
        // Typed before the echo: not timed, and the first still is.
        all.pressed(in: "a", at: 1.02)
        let other = all.answered(.bytes, in: "b", at: 1.025)
        let echoed = all.answered(.bytes, in: "a", at: 1.03)
        let again = all.answered(.bytes, in: "a", at: 1.5)
        #expect(other == nil)
        #expect(echoed == 1)
        #expect(again == nil)
        all.echoed(.bytes, after: 30)
        #expect(all.summary(at: 2, header: []).contains("Key to glyph: p50 30.0, p95 30.0, p99 30.0, max 30.0 ms (1); 0 without"))
    }

    @Test func aKeyWithoutAnEchoIsCountedApart() {
        var all = TermMeasurements(started: 0)
        all.pressed(in: "a", at: 0)
        let late = all.answered(.screen, in: "a", at: 9)
        #expect(late == nil)
        #expect(all.runs[.screen]?.silent == 1)
        // One never answered gives way to a later key.
        all.pressed(in: "a", at: 10)
        all.pressed(in: "a", at: 20)
        let echoed = all.answered(.screen, in: "a", at: 20.04)
        #expect(echoed == 20)
    }

    @Test func ratesCountOnlyTheTimeATerminalWasOpen() {
        var all = TermMeasurements(started: 0)
        all.opened(.bytes, at: 10)
        all.opened(.bytes, at: 20)
        all.received(.bytes, bytes: 60 * 1024)
        all.closed(.bytes, at: 40)
        all.closed(.bytes, at: 70)
        all.closed(.bytes, at: 80)
        let text = all.summary(at: 1000, header: ["App 1"])
        #expect(text.contains("App 1"))
        #expect(text.contains("Open: 1 min 0 s, at most 2 at once"))
        #expect(text.contains("Received: 60.0 KB in 1 messages, 60.0 KB a minute"))
        #expect(!text.contains("term_screen"))
    }

    @Test func aTerminalOpenBeforeRecordingCounts() {
        var all = TermMeasurements(started: 100, open: [.screen: 1, .bytes: 0])
        all.received(.screen, bytes: 1024)
        all.closed(.screen, at: 130)
        let text = all.summary(at: 200, header: [])
        #expect(text.contains("Open: 30 s"))
        #expect(text.contains("2.0 KB a minute"))
        #expect(!text.contains("term_bytes"))
    }

    @Test func missedRefreshesAreOutOfThoseTheDisplayHad() {
        var all = TermMeasurements(started: 0)
        for _ in 0..<98 { all.refreshed(.bytes, interval: 1.0 / 120, missed: 0) }
        all.refreshed(.bytes, interval: 1.0 / 60, missed: 1)
        all.refreshed(.bytes, interval: 0, missed: 5)
        let text = all.summary(at: 1, header: [])
        #expect(text.contains("Display: 120 Hz (8.33 ms)"))
        #expect(text.contains("Missed refreshes: 1 of 100 (1.00%)"))
    }

    @Test func memoryKeepsTheStartAndTheMost() {
        var all = TermMeasurements(started: 0)
        for size in [100, 180, 150] { all.memory(size << 20) }
        all.panes(5, each: 21 << 20)
        all.panes(1, each: 22 << 20)
        all.panes(5, each: 20 << 20)
        let text = all.summary(at: 1, header: [])
        #expect(text.contains("App: 100.0 MB at the start, 150.0 MB now, 180.0 MB at most"))
        #expect(text.contains("Test with 1 pane: 22.0 MB each\n  Test with 5 panes: 20.0 MB each"))
    }
}
