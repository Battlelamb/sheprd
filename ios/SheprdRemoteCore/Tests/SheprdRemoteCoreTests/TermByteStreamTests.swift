import Foundation
import Testing
@testable import SheprdRemoteCore

/// Two windows on one pane share its attach: both stay live, at a size both
/// can show, and the computer hears what the slower one applied.
struct TermByteStreamTests {
    private let first = UUID(), second = UUID()
    private let pane = "core:t1"

    private func bytes(_ seq: UInt64, reset: Bool = false) -> TermBytes {
        TermBytes(pane: pane, seq: seq, reset: reset, data: Data("x".utf8))
    }

    private func reader() -> (AsyncStream<TermPaneEvent>, AsyncStream<TermPaneEvent>.Continuation) {
        AsyncStream.makeStream(of: TermPaneEvent.self)
    }

    private func seqs(_ events: AsyncStream<TermPaneEvent>) async -> [UInt64] {
        var all: [UInt64] = []
        for await case let .bytes(bytes) in events { all.append(bytes.seq) }
        return all
    }

    @Test func theSizeFitsEveryWindow() {
        var stream = TermByteStream()
        #expect(stream.size == nil)
        stream.join(first, size: TermSize(cols: 120, rows: 20), continuation: reader().1)
        stream.join(second, size: TermSize(cols: 46, rows: 60), continuation: reader().1)
        #expect(stream.size == TermSize(cols: 46, rows: 20))
        // Wider than the other window needs: nothing to ask.
        #expect(stream.resize(first, to: TermSize(cols: 140, rows: 20)) == false)
        #expect(stream.resize(first, to: TermSize(cols: 140, rows: 30)) == true)
        #expect(stream.size == TermSize(cols: 46, rows: 30))
        #expect(stream.resize(UUID(), to: TermSize(cols: 20, rows: 5)) == false)
        #expect(stream.leave(second) == true)
        #expect(stream.leave(second) == false)
        #expect(stream.size == TermSize(cols: 140, rows: 30))
    }

    @Test func aWindowThatJoinsWaitsForAPaint() async {
        var stream = TermByteStream()
        let (one, oneEnd) = reader(), (two, twoEnd) = reader()
        let size = TermSize(cols: 46, rows: 30)
        stream.join(first, size: size, continuation: oneEnd)
        stream.deliver(bytes(1, reset: true))
        stream.join(second, size: size, continuation: twoEnd)
        stream.deliver(bytes(2))
        stream.deliver(bytes(3, reset: true))
        stream.deliver(bytes(4))
        stream.end()
        #expect(await seqs(one) == [1, 2, 3, 4])
        #expect(await seqs(two) == [3, 4])
    }

    @Test func theSlowestWindowSetsTheCredit() {
        var stream = TermByteStream()
        let size = TermSize(cols: 46, rows: 30)
        stream.join(first, size: size, continuation: reader().1)
        stream.join(second, size: size, continuation: reader().1)
        stream.deliver(bytes(10, reset: true))
        stream.applied(first, through: 10)
        #expect(stream.dueAck() == nil)
        stream.applied(second, through: 10)
        #expect(stream.dueAck() == 10)
        #expect(stream.dueAck() == nil)
        stream.deliver(bytes(20))
        stream.applied(first, through: 20)
        #expect(stream.dueAck() == nil)
        // The slow one goes: its share no longer holds the computer back.
        #expect(stream.leave(second) == true)
        #expect(stream.dueAck() == 20)
    }

    @Test func bytesNobodyCouldUseCountAsApplied() {
        var stream = TermByteStream()
        let size = TermSize(cols: 46, rows: 30)
        stream.join(first, size: size, continuation: reader().1)
        stream.deliver(bytes(10, reset: true))
        stream.join(second, size: size, continuation: reader().1)
        // The first leaves before the paint the second waits for, with
        // bytes unacknowledged: a computer out of credit would never paint.
        #expect(stream.leave(first) == true)
        #expect(stream.dueAck() == 10)
        stream.deliver(bytes(12))
        #expect(stream.dueAck() == 12)
        stream.deliver(bytes(15, reset: true))
        #expect(stream.dueAck() == nil)
    }

    @Test func aNewSocketStartsTheCountAgain() {
        var stream = TermByteStream()
        stream.join(first, size: TermSize(cols: 46, rows: 30), continuation: reader().1)
        stream.deliver(bytes(90_000, reset: true))
        stream.applied(first, through: 90_000)
        #expect(stream.dueAck() == 90_000)
        stream.restart()
        // Still for the old socket.
        stream.applied(first, through: 90_000)
        #expect(stream.dueAck() == nil)
        stream.deliver(bytes(400, reset: true))
        stream.applied(first, through: 400)
        #expect(stream.dueAck() == 400)
    }

    @Test func twoWindowsStayLiveOnOneAttach() async {
        let computer = FakeComputer()
        await computer.setPing("https://lan", mac)
        let link = ComputerLink(fingerprint: mac, origins: ["https://lan"], io: await computer.io())
        await link.start()
        await until { await computer.connects.count == 1 }
        let wide = TermSize(cols: 120, rows: 40), narrow = TermSize(cols: 46, rows: 30)

        let one = await link.attachBytes(pane: pane, size: wide, reader: first)
        await computer.emit(.termBytes(bytes(1, reset: true)))
        var oneEvents = one.makeAsyncIterator()
        #expect(await oneEvents.next() == .bytes(bytes(1, reset: true)))

        let two = await link.attachBytes(pane: pane, size: narrow, reader: second)
        await computer.emit(.termBytes(bytes(2, reset: true)))
        await computer.emit(.termBytes(bytes(3)))
        var twoEvents = two.makeAsyncIterator()
        for expected in [bytes(2, reset: true), bytes(3)] {
            #expect(await oneEvents.next() == .bytes(expected))
            #expect(await twoEvents.next() == .bytes(expected))
        }
        await link.ackBytes(pane: pane, seq: 3, reader: first)
        await link.ackBytes(pane: pane, seq: 3, reader: second)

        // The narrow window closes: the terminal grows back, still attached.
        await link.detachBytes(pane: pane, reader: second)
        #expect(await twoEvents.next() == nil)
        await link.detachBytes(pane: pane, reader: first)
        #expect(await oneEvents.next() == nil)
        await until { await computer.sent.count == 5 }
        #expect(await computer.sent == [
            .termAttach(pane: pane, size: wide), .termAttach(pane: pane, size: narrow), .termAck(pane: pane, seq: 3),
            .termAttach(pane: pane, size: wide), .termDetach(pane: pane),
        ])
        await link.stop()
    }

    @Test func aRefusalEndsEveryWindow() async {
        let computer = FakeComputer()
        await computer.setPing("https://lan", mac)
        let link = ComputerLink(fingerprint: mac, origins: ["https://lan"], io: await computer.io())
        await link.start()
        await until { await computer.connects.count == 1 }
        let size = TermSize(cols: 46, rows: 30)
        let one = await link.attachBytes(pane: pane, size: size, reader: first)
        let two = await link.attachBytes(pane: pane, size: size, reader: second)
        await computer.emit(.refused(.term(pane: pane), message: "gone"))
        for events in [one, two] {
            var last: TermPaneEvent?
            for await event in events { last = event }
            #expect(last == .ended("gone"))
        }
        await link.stop()
    }
}
