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

    @Test func aLongStallCountsEveryMissedRefresh() {
        var stats = TermFrameStats()
        let refresh = 1.0 / 120
        stats.tick(at: 0, interval: refresh)
        stats.record(at: 0, work: 1)
        // 50 ms at 120 Hz: six intervals, so five refreshes went by unseen.
        stats.tick(at: 0.05, interval: refresh)
        stats.record(at: 0.05, work: 1)
        #expect(stats.summary(at: 0.05)?.late == 5)
    }
}

/// When the Labs renderer's display link pauses and publishes timing.
struct TermFramePacerTests {
    private let refresh = 1.0 / 120

    @Test func pausesAfterHalfASecondIdle() {
        var pacer = TermFramePacer()
        var paused = false
        for index in 0...TermFramePacer.idleLimit {
            paused = pacer.idle(at: Double(index) * refresh, holding: false).pause
        }
        #expect(paused)
    }

    @Test func keepsTickingWhileOutputIsHeld() {
        var pacer = TermFramePacer()
        // Two seconds of ticks with a hold on: the emulator's one-second
        // limit must get a frame read to release it.
        for index in 0..<240 {
            #expect(!pacer.idle(at: Double(index) * refresh, holding: true).pause)
        }
        #expect(pacer.idle(at: 2, holding: false).pause)
    }

    @Test func aDrawnFrameRestartsTheIdleCount() {
        var pacer = TermFramePacer()
        for index in 0..<TermFramePacer.idleLimit {
            _ = pacer.idle(at: Double(index) * refresh, holding: false)
        }
        _ = pacer.drew(at: 0.5, work: 1)
        #expect(!pacer.idle(at: 0.51, holding: false).pause)
    }

    @Test func aQuickRunStillPublishesItsTiming() {
        var pacer = TermFramePacer()
        // Everything drawn within the first half second, then idle.
        for index in 0..<10 {
            let time = Double(index) * refresh
            pacer.tick(at: time, interval: refresh)
            #expect(pacer.drew(at: time, work: 2) == nil)
        }
        var published: [TermFrameStats.Summary] = []
        var index = 10
        while true {
            let time = Double(index) * refresh
            pacer.tick(at: time, interval: refresh)
            let idle = pacer.idle(at: time, holding: false)
            if let summary = idle.summary { published.append(summary) }
            if idle.pause { break }
            index += 1
        }
        #expect(published.count == 1)
        #expect(published.first?.frames == 10)
    }

    @Test func publishesEveryHalfSecondWhileDrawing() {
        var pacer = TermFramePacer()
        var published = 0
        for index in 0..<121 {
            let time = Double(index) * refresh
            pacer.tick(at: time, interval: refresh)
            if pacer.drew(at: time, work: 1) != nil { published += 1 }
        }
        #expect(published == 2)
    }

    @Test func aResumeStartsANewHalfSecond() throws {
        var pacer = TermFramePacer()
        _ = pacer.drew(at: 0, work: 1)
        var time = 0.0
        while !pacer.idle(at: time, holding: false).pause { time += refresh }
        // Paused for five seconds, then output comes again.
        pacer.resumed()
        let resumed = time + 5
        for index in 0..<30 {
            let now = resumed + Double(index) * refresh
            pacer.tick(at: now, interval: refresh)
            #expect(pacer.drew(at: now, work: 1) == nil)
        }
        let now = resumed + 60 * refresh
        pacer.tick(at: now, interval: refresh)
        let drawn = pacer.drew(at: now, work: 1)
        let summary = try #require(drawn)
        #expect(summary.frames == 31)
        #expect(summary.fps > 50 && summary.fps < 70)
    }
}
