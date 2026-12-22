import Foundation
import SheprdRemoteCore
@testable import SheprdTerminal
import Testing

/// Choosing the Labs renderer fed live bytes or the current screen view.
struct TermLiveModeTests {
    @Test func bytesOnlyWhenEverythingAllows() {
        #expect(TermLiveMode(labs: true, capable: true, available: true, unsupported: false) == .bytes)
    }

    @Test func fallsBackToTheScreenOtherwise() {
        #expect(TermLiveMode(labs: false, capable: true, available: true, unsupported: false) == .screen)
        #expect(TermLiveMode(labs: true, capable: false, available: true, unsupported: false) == .screen)
        #expect(TermLiveMode(labs: true, capable: true, available: false, unsupported: false) == .screen)
        #expect(TermLiveMode(labs: true, capable: true, available: true, unsupported: true) == .screen)
        #expect(TermLiveMode(labs: true, capable: true, available: true, unsupported: false, voiceOver: true) == .screen)
    }
}

/// `TermPaneEvent` to what the emulator applies.
struct TermLiveStepTests {
    private func bytes(_ seq: UInt64, reset: Bool = false, _ text: String = "x",
                       columns: Int? = nil, rows: Int? = nil) -> TermPaneEvent {
        .bytes(TermBytes(pane: "p", seq: seq, reset: reset, data: Data(text.utf8), columns: columns, rows: rows))
    }

    @Test func bytesApplyInOrder() {
        #expect(TermLiveStep(bytes(5, "hello")) == .apply(.bytes(Data("hello".utf8)), seq: 5, size: nil))
    }

    @Test func aPaintResetsAtTheSizeItCarries() {
        #expect(TermLiveStep(bytes(9, reset: true, "paint", columns: 80, rows: 24))
            == .apply(.reset(Data("paint".utf8)), seq: 9, size: TermSize(cols: 80, rows: 24)))
    }

    @Test func aPaintWithoutOrWithABadSizeKeepsTheCurrentOne() {
        #expect(TermLiveStep(bytes(1, reset: true)) == .apply(.reset(Data("x".utf8)), seq: 1, size: nil))
        #expect(TermLiveStep(bytes(1, reset: true, columns: 80)) == .apply(.reset(Data("x".utf8)), seq: 1, size: nil))
        #expect(TermLiveStep(bytes(1, reset: true, columns: 0, rows: 24)) == .apply(.reset(Data("x".utf8)), seq: 1, size: nil))
    }

    @Test func aPaintCannotAskForAHugeEmulator() {
        #expect(TermLiveStep(bytes(1, reset: true, columns: 65535, rows: 65535))
            == .apply(.reset(Data("x".utf8)), seq: 1, size: TermLiveStep.largestPaint))
        #expect(TermLiveStep(bytes(1, reset: true, columns: 300, rows: 9000))
            == .apply(.reset(Data("x".utf8)), seq: 1, size: TermSize(cols: 300, rows: 500)))
    }

    @Test func columnsAndRowsOnPlainBytesAreIgnored() {
        #expect(TermLiveStep(bytes(2, columns: 10, rows: 10)) == .apply(.bytes(Data("x".utf8)), seq: 2, size: nil))
    }

    @Test func unsupportedAndEndedEndTheStream() {
        #expect(TermLiveStep(.unsupported) == .unsupported)
        #expect(TermLiveStep(.ended("gone")) == .ended("gone"))
    }
}

/// Acknowledging applied bytes without a message per chunk.
struct TermAckPacerTests {
    @Test func aPaintIsAcknowledgedAtOnce() {
        var pacer = TermAckPacer()
        #expect(pacer.applied(through: 100, reset: true) == 100)
        #expect(pacer.flush() == nil)
    }

    @Test func smallChunksWaitForTheQuietFlush() {
        var pacer = TermAckPacer()
        _ = pacer.applied(through: 10, reset: true)
        #expect(pacer.applied(through: 20, reset: false) == nil)
        #expect(pacer.applied(through: 30, reset: false) == nil)
        #expect(pacer.flush() == 30)
        #expect(pacer.flush() == nil)
    }

    @Test func aBusyStreamIsAcknowledgedEveryThreshold() {
        var pacer = TermAckPacer()
        _ = pacer.applied(through: 10, reset: true)
        #expect(pacer.applied(through: 10 + TermAckPacer.threshold - 1, reset: false) == nil)
        #expect(pacer.applied(through: 10 + TermAckPacer.threshold, reset: false) == 10 + TermAckPacer.threshold)
    }

    @Test func aResizePaintKeepsCounting() {
        var pacer = TermAckPacer()
        _ = pacer.applied(through: 50, reset: true)
        _ = pacer.applied(through: 70, reset: false)
        #expect(pacer.applied(through: 200, reset: true) == 200)
    }

    @Test func aPaintAfterAReconnectStartsFromZero() {
        var pacer = TermAckPacer()
        _ = pacer.applied(through: 90_000, reset: true)
        _ = pacer.applied(through: 95_000, reset: false)
        // A new attach counts from zero again; its paint and what follows
        // are acknowledged by their own numbers.
        #expect(pacer.applied(through: 400, reset: true) == 400)
        #expect(pacer.applied(through: 500, reset: false) == nil)
        #expect(pacer.flush() == 500)
    }
}

/// The feed applies, acknowledges, and reports how the stream ended.
struct TermLiveFeedTests {
    final class Log: @unchecked Sendable {
        private let lock = NSLock()
        private var applied: [(TermStreamEvent, TermSize?)] = []
        private var acked: [UInt64] = []
        func apply(_ event: TermStreamEvent, _ size: TermSize?) { lock.withLock { applied.append((event, size)) } }
        func ack(_ seq: UInt64) { lock.withLock { acked.append(seq) } }
        var events: [TermStreamEvent] { lock.withLock { applied.map(\.0) } }
        var sizes: [TermSize?] { lock.withLock { applied.map(\.1) } }
        var acks: [UInt64] { lock.withLock { acked } }
    }

    private func feed(_ log: Log) -> TermLiveFeed {
        TermLiveFeed(apply: { log.apply($0, $1) }, ack: { log.ack($0) }, quiet: .milliseconds(5))
    }

    @Test func appliesThenAcknowledgesEverythingOnceQuiet() async throws {
        let log = Log()
        let (events, continuation) = AsyncStream.makeStream(of: TermPaneEvent.self)
        let feed = feed(log)
        let running = Task { await feed.run(events) }
        continuation.yield(.bytes(TermBytes(pane: "p", seq: 3, reset: true, data: Data("abc".utf8), columns: 90, rows: 30)))
        continuation.yield(.bytes(TermBytes(pane: "p", seq: 5, reset: false, data: Data("de".utf8))))
        // Quiet long enough for the flush, still attached.
        for _ in 0..<200 where log.acks.last != 5 { try await Task.sleep(for: .milliseconds(5)) }
        #expect(log.acks == [3, 5])
        continuation.yield(.unsupported)
        #expect(await running.value == .unsupported)
        #expect(log.events == [.reset(Data("abc".utf8)), .bytes(Data("de".utf8))])
        #expect(log.sizes == [TermSize(cols: 90, rows: 30), nil])
    }

    @Test func endsWithTheComputersReason() async {
        let log = Log()
        let (events, continuation) = AsyncStream.makeStream(of: TermPaneEvent.self)
        continuation.yield(.ended("no such terminal"))
        #expect(await feed(log).run(events) == .ended("no such terminal"))
    }

    @Test func aClosedStreamEnds() async {
        let log = Log()
        let (events, continuation) = AsyncStream.makeStream(of: TermPaneEvent.self)
        continuation.finish()
        #expect(await feed(log).run(events) == .ended(nil))
        #expect(log.acks.isEmpty)
    }
}

/// One gesture goes to one place.
struct TermScrollRouteTests {
    @Test func primaryScreenScrollsLocally() {
        #expect(TermScrollRoute(alternateScreen: false, mouseTracking: false) == .local)
    }

    @Test func alternateScreenOrMouseSendsNotches() {
        #expect(TermScrollRoute(alternateScreen: true, mouseTracking: false) == .remote)
        #expect(TermScrollRoute(alternateScreen: false, mouseTracking: true) == .remote)
    }
}

/// A swipe as wheel notches, as the current view sends them.
struct TermWheelSwipeTests {
    @Test func aNotchPerLineOfTravel() {
        var swipe = TermWheelSwipe()
        #expect(swipe.moved(to: 5, line: 10) == 0)
        #expect(swipe.moved(to: 25, line: 10) == 2)
        #expect(swipe.moved(to: 31, line: 10) == 1)
        #expect(swipe.moved(to: -10, line: 10) == -4)
    }

    @Test func coastsClampedAndStartsOver() {
        var swipe = TermWheelSwipe()
        _ = swipe.moved(to: 30, line: 10)
        #expect(swipe.ended(at: 30, predicted: 90, line: 10) == 6)
        #expect(swipe.moved(to: 10, line: 10) == 1)
        #expect(swipe.ended(at: 0, predicted: 10_000, line: 10) == TermWheelSwipe.coastLimit)
        #expect(swipe.ended(at: 0, predicted: -10_000, line: 10) == -TermWheelSwipe.coastLimit)
    }
}

/// The size asked of the computer.
struct TermSizeFittingTests {
    @Test func fitsWholeCells() {
        #expect(TermSize.fitting(width: 390, height: 600, cell: CGSize(width: 7.2, height: 14.3))
            == TermSize(cols: 54, rows: 41))
    }

    @Test func aHugeRoomIsCappedNotOverflowed() {
        #expect(TermSize.fitting(width: .greatestFiniteMagnitude, height: .greatestFiniteMagnitude,
                                 cell: CGSize(width: 7, height: 14)) == TermSize(cols: 400, rows: 200))
    }

    @Test func tooSmallIsNil() {
        #expect(TermSize.fitting(width: 100, height: 600, cell: CGSize(width: 7, height: 14)) == nil)
        #expect(TermSize.fitting(width: 390, height: 50, cell: CGSize(width: 7, height: 14)) == nil)
        #expect(TermSize.fitting(width: 390, height: 600, cell: .zero) == nil)
    }
}
