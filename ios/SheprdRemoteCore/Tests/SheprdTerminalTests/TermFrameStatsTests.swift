@testable import SheprdTerminal
import Testing

/// The Labs renderer's frame timing.
struct TermFrameStatsTests {
    @Test func summarizesWorkAndLateFrames() throws {
        var stats = TermFrameStats()
        let refresh = 1.0 / 120
        for index in 0..<100 {
            // Tick 50 comes two refreshes after the one before it.
            let time = Double(index) * refresh + (index >= 50 ? refresh : 0)
            stats.tick(at: time, interval: refresh)
            stats.record(at: time, work: Double(index % 10))
        }
        let summarized = stats.summary(at: 101 * refresh)
        let summary = try #require(summarized)
        #expect(summary.frames == 100)
        #expect(summary.late == 1)
        #expect(summary.p50 == 5 || summary.p50 == 4)
        #expect(summary.worst == 9)
        #expect(abs(summary.refresh - 8.333) < 0.01)
        #expect(summary.fps > 110 && summary.fps < 125)
        let empty = stats.summary(at: 2)
        #expect(empty == nil)
    }

    @Test func aResumeIsNotALateFrame() {
        var stats = TermFrameStats()
        stats.tick(at: 0, interval: 0.008)
        stats.record(at: 0, work: 1)
        stats.resumed()
        stats.tick(at: 5, interval: 0.008)
        stats.record(at: 5, work: 1)
        let summary = stats.summary(at: 5)
        #expect(summary?.late == 0)
    }

    @Test func idleTicksBetweenFramesAreNotLate() {
        var stats = TermFrameStats()
        for index in 0..<10 {
            let time = Double(index) * 0.008
            stats.tick(at: time, interval: 0.008)
            // Output only every third tick.
            if index % 3 == 0 { stats.record(at: time, work: 1) }
        }
        let summary = stats.summary(at: 0.08)
        #expect(summary?.late == 0)
        #expect(summary?.frames == 4)
    }
}
