import Foundation
import Testing
@testable import SheprdRemoteCore

/// A terminal followed as raw output: the messages read and write as the
/// computer's, and the link hands a pane's bytes to its own stream, attaches
/// again after a reconnect, and ends the stream when the computer stops it.
struct TermBytesTests {
    /// The window that follows, where one does.
    private let window = UUID()

    private func decode(_ json: String) throws -> LiveEvent {
        try JSONDecoder().decode(LiveEvent.self, from: Data(json.utf8))
    }

    private func object(_ request: LiveRequest) throws -> [String: Any] {
        try #require(try JSONSerialization.jsonObject(with: JSONEncoder().encode(request)) as? [String: Any])
    }

    @Test func decodesAPaintAndLiveBytes() throws {
        let paint = try decode(#"{"type":"term_bytes","pane":"core:t1","seq":3,"reset":true,"data":"G1tt","columns":46,"rows":30}"#)
        #expect(paint == .termBytes(TermBytes(pane: "core:t1", seq: 3, reset: true, data: Data([0x1B, 0x5B, 0x6D]), columns: 46, rows: 30)))
        let live = try decode(#"{"type":"term_bytes","pane":"core:t1","seq":4,"reset":false,"data":"YQ=="}"#)
        #expect(live == .termBytes(TermBytes(pane: "core:t1", seq: 4, reset: false, data: Data("a".utf8))))
        #expect(try decode(#"{"type":"term_unsupported","pane":"p2"}"#) == .termUnsupported(pane: "p2"))
        #expect(throws: (any Error).self) {
            try decode(#"{"type":"term_bytes","pane":"p","seq":1,"reset":false,"data":"not base64!"}"#)
        }
    }

    @Test func decodesTheDaemonsFixtures() throws {
        let paint = try JSONDecoder().decode(LiveEvent.self, from: WireTests.fixture("term_bytes"))
        #expect(paint == .termBytes(TermBytes(pane: "core:t1", seq: 9, reset: true, data: Data("\u{1B}[2Jhello".utf8), columns: 46, rows: 30)))
        let unsupported = try JSONDecoder().decode(LiveEvent.self, from: WireTests.fixture("term_unsupported"))
        #expect(unsupported == .termUnsupported(pane: "p2"))
        let home = try JSONDecoder().decode(LiveEvent.self, from: WireTests.fixture("home"))
        guard case let .home(home) = home else { Issue.record("not a home"); return }
        #expect(home.streamsTermBytes)
    }

    @Test func encodesAttachDetachAndAck() throws {
        let attach = try object(.termAttach(pane: "core:t1", size: TermSize(cols: 46, rows: 30)))
        #expect(attach["type"] as? String == "term_attach")
        #expect(attach["pane"] as? String == "core:t1")
        #expect(attach["columns"] as? Int == 46)
        #expect(attach["rows"] as? Int == 30)
        #expect(attach.count == 4)
        let detach = try object(.termDetach(pane: "core:t1"))
        #expect(detach as NSDictionary == ["type": "term_detach", "pane": "core:t1"])
        let ack = try object(.termAck(pane: "core:t1", seq: 262_144))
        #expect(ack as NSDictionary == ["type": "term_ack", "pane": "core:t1", "seq": 262_144])
    }

    @Test func readsTheCapability() throws {
        let json = #"{"type":"home","home":{"api":1,"capabilities":["term_bytes"],"computer":"mac","fingerprint":"AB","connected":true,"waiting":0,"workspaces":[]}}"#
        guard case let .home(home) = try decode(json) else { Issue.record("not a home"); return }
        #expect(home.streamsTermBytes)
        let older = #"{"type":"home","home":{"api":1,"computer":"mac","fingerprint":"AB","connected":true,"waiting":0,"workspaces":[]}}"#
        guard case let .home(old) = try decode(older) else { Issue.record("not a home"); return }
        #expect(!old.streamsTermBytes)
    }

    @Test func streamsAPanesBytesAndAttachesAgainAfterAReconnect() async throws {
        let computer = FakeComputer()
        await computer.setPing("https://lan", mac)
        let link = ComputerLink(fingerprint: mac, origins: ["https://lan"], io: await computer.io())
        let size = TermSize(cols: 46, rows: 30)
        let events = await link.attachBytes(pane: "core:t1", size: size, reader: window)
        await link.start()
        await until { await computer.sent.count == 1 }
        #expect(await computer.sent == [.termAttach(pane: "core:t1", size: size)])

        let paint = TermBytes(pane: "core:t1", seq: 5, reset: true, data: Data("paint".utf8), columns: 46, rows: 30)
        await computer.emit(.termBytes(paint))
        // Another pane's bytes do not reach this stream.
        await computer.emit(.termBytes(TermBytes(pane: "core:t2", seq: 1, reset: true, data: Data("x".utf8))))
        var iterator = events.makeAsyncIterator()
        #expect(await iterator.next() == .bytes(paint))
        await link.ackBytes(pane: "core:t1", seq: 5, reader: window)
        await until { await computer.sent.count == 2 }
        #expect(await computer.sent.last == .termAck(pane: "core:t1", seq: 5))

        await computer.drop()
        await link.networkChanged()
        await until { await computer.sent.count == 3 }
        #expect(await computer.sent.last == .termAttach(pane: "core:t1", size: size))

        let wider = TermSize(cols: 60, rows: 30)
        await link.resizeBytes(pane: "core:t1", size: wider, reader: window)
        await link.resizeBytes(pane: "core:t1", size: wider, reader: window)
        await until { await computer.sent.count == 4 }
        #expect(await computer.sent.last == .termAttach(pane: "core:t1", size: wider))

        await link.detachBytes(pane: "core:t1", reader: window)
        await until { await computer.sent.count == 5 }
        #expect(await computer.sent.last == .termDetach(pane: "core:t1"))
        #expect(await iterator.next() == nil)
        // Detached, an ack goes nowhere.
        await link.ackBytes(pane: "core:t1", seq: 9, reader: window)
        #expect(await computer.sent.count == 5)
        await link.stop()
    }

    @Test func endsTheStreamWhenTheTerminalHasNoBytesOrCannotGoOn() async {
        let computer = FakeComputer()
        await computer.setPing("https://lan", mac)
        let link = ComputerLink(fingerprint: mac, origins: ["https://lan"], io: await computer.io())
        await link.start()
        await until { await computer.connects.count == 1 }
        let size = TermSize(cols: 46, rows: 30)

        let herdr1 = await link.attachBytes(pane: "p2", size: size, reader: window)
        await computer.emit(.termUnsupported(pane: "p2"))
        var events: [TermPaneEvent] = []
        for await event in herdr1 { events.append(event) }
        #expect(events == [.unsupported])

        let gone = await link.attachBytes(pane: "core:t1", size: size, reader: window)
        await computer.emit(.refused(.term(pane: "core:t1"), message: "no such terminal"))
        events = []
        for await event in gone { events.append(event) }
        #expect(events == [.ended("no such terminal")])
        // Ended on the phone, so stopped on the computer too.
        await until { await computer.sent.last == .termDetach(pane: "core:t1") }
        await link.stop()
    }

    @Test func oneModePerPaneIsAskedForAfterAReconnect() async {
        let computer = FakeComputer()
        await computer.setPing("https://lan", mac)
        let link = ComputerLink(fingerprint: mac, origins: ["https://lan"], io: await computer.io())
        await link.start()
        await until { await computer.connects.count == 1 }
        let size = TermSize(cols: 46, rows: 30)
        let screen = LiveView.term(pane: "core:t1")

        // Screen, then bytes: a reconnect attaches only.
        await link.watch(screen, size: size)
        let bytes = await link.attachBytes(pane: "core:t1", size: size, reader: window)
        await until { await computer.sent.count == 2 }
        await computer.drop()
        await link.networkChanged()
        await until { await computer.sent.count == 3 }
        #expect(await computer.sent.last == .termAttach(pane: "core:t1", size: size))

        // Bytes, then screen: the stream ends without a detach, and a
        // reconnect subscribes only.
        await link.watch(screen, size: size)
        for await _ in bytes {}
        await until { await computer.sent.count == 4 }
        await computer.drop()
        await link.networkChanged()
        await until { await computer.sent.count == 5 }
        let sent = await computer.sent
        #expect(sent.suffix(2) == [
            .subscribe(screen, since: nil, size: size, background: false),
            .subscribe(screen, since: nil, size: size, background: false),
        ])
        await link.stop()
    }

    @Test func aTerminalFollowedAsBytesScrolls() async {
        let computer = FakeComputer()
        await computer.setPing("https://lan", mac)
        let link = ComputerLink(fingerprint: mac, origins: ["https://lan"], io: await computer.io())
        await link.start()
        await until { await computer.connects.count == 1 }
        // Held until the end: a stream let go detaches.
        let events = await link.attachBytes(pane: "core:t1", size: TermSize(cols: 46, rows: 30), reader: window)
        await link.scroll(pane: "core:t1", lines: -3)
        await until { await computer.sent.count == 2 }
        #expect(await computer.sent.last == .termScroll(pane: "core:t1", lines: -3))
        await link.stop()
        withExtendedLifetime(events) {}
    }

    @Test func lettingGoOfTheStreamDetaches() async {
        let computer = FakeComputer()
        await computer.setPing("https://lan", mac)
        let link = ComputerLink(fingerprint: mac, origins: ["https://lan"], io: await computer.io())
        await link.start()
        await until { await computer.connects.count == 1 }
        let size = TermSize(cols: 46, rows: 30)
        var events: AsyncStream<TermPaneEvent>? = await link.attachBytes(pane: "core:t1", size: size, reader: window)
        #expect(events != nil)
        events = nil
        await until { await computer.sent.count == 2 }
        #expect(await computer.sent == [.termAttach(pane: "core:t1", size: size), .termDetach(pane: "core:t1")])
        await link.stop()
    }
}
