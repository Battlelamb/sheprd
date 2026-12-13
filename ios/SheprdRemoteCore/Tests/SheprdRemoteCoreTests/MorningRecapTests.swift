import Foundation
import Testing
@testable import SheprdRemoteCore

struct MorningRecapTests {
    let now = Date(timeIntervalSince1970: 100_000)
    func item(_ n: UInt64, _ tone: Home.PullRequest.Tone, seen: UInt64? = nil) throws -> MorningRecap.Item {
        try #require(MorningRecap.Item(.init(number: n, url: "https://github.com/org/r/pull/\(n)", tone: tone), desktopSeen: seen))
    }

    @Test func changedBadgesOnlyAfterFourHours() throws {
        let ready = try item(1, .ready)
        let held = try item(2, .held)
        let attention = try item(1, .attention)
        var state = MorningRecap()
        state.resume(at: now)
        #expect(state.changes(in: [ready], at: now.addingTimeInterval(14400)).isEmpty)
        state.leave(at: now, items: [ready])
        state.resume(at: now.addingTimeInterval(14399))
        #expect(state.changes(in: [held], at: now.addingTimeInterval(14399)).isEmpty)
        state.leave(at: now, items: [ready])
        let data = try JSONEncoder().encode(state)
        state = try JSONDecoder().decode(MorningRecap.self, from: data)
        state.resume(at: now.addingTimeInterval(14400))
        #expect(state.changes(in: [ready, held, held], at: now.addingTimeInterval(14400)) == [held])
        #expect(state.changes(in: [attention], at: now.addingTimeInterval(14400)) == [attention])
        let later = now.addingTimeInterval(16000)
        #expect(state.changes(in: [attention], at: later).isEmpty)
        state.present([held])
        #expect(state.changes(in: [held, attention], at: later) == [held])
        let reviewed = try item(2, .held, seen: UInt64(now.timeIntervalSince1970) + 3000)
        #expect(state.changes(in: [held, reviewed], at: now.addingTimeInterval(14400)).isEmpty)
        #expect(MorningRecap.Item(.init(number: 2, url: held.id, tone: .merged), desktopSeen: nil) == nil)
        #expect(MorningRecap.Item(.init(number: 3, url: held.id, tone: .ready), desktopSeen: nil) == nil)
    }

    @Test func replayOnlyAfterSnoozeOrNewAbsence() throws {
        let changed = try item(5, .ready)
        var state = MorningRecap()
        state.leave(at: now.addingTimeInterval(-14400), items: [])
        state.resume(at: now)
        state.present([changed])
        state.leave(at: now, items: [changed])
        state.resume(at: now.addingTimeInterval(50))
        #expect(state.animated && !state.seen)
        state.present([changed], opened: true)
        state.later(at: now)
        state.leave(at: now, items: [changed])
        state.resume(at: now.addingTimeInterval(14399))
        #expect(state.changes(in: [changed], at: now.addingTimeInterval(14399)).isEmpty)
        state.resume(at: now.addingTimeInterval(14400))
        #expect(!state.animated && !state.seen)
        #expect(state.changes(in: [changed], at: now.addingTimeInterval(14400)) == [changed])
    }
}
