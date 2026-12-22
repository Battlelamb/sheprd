import Foundation
import Network
@testable import SheprdRelay
@testable import SheprdRemoteCore
import Testing

/// A session whose `receive` waits, as a WebSocket's does, until the relay
/// drops it or it is closed.
private actor WaitingSession: RelayCarried {
    private var waiting: CheckedContinuation<Void, Never>?
    private let replyToClose: Bool
    private var reply: ArraySlice<Data> = []
    private var ended = false
    private var dropped = false
    private(set) var closed = false
    private(set) var sentClose = false
    private(set) var sent = Data()

    init(replyToClose: Bool = false) {
        self.replyToClose = replyToClose
    }

    func send(_ bytes: Data) async throws { sent.append(bytes) }

    func receive() async throws -> Data? {
        if !ended { await withCheckedContinuation { waiting = $0 } }
        if dropped { throw RelaySession.Failure.closed }
        return reply.popFirst()
    }

    func finishSending() {
        sentClose = true
        if replyToClose { end() }
    }

    func peerClose(after chunks: [Data] = []) {
        reply = chunks[...]
        end()
    }

    func abort() async { await close() }

    /// The relay went away: the pending `receive` ends.
    func drop() {
        dropped = true
        end()
    }

    func close() async {
        closed = true
        end()
    }

    private func end() {
        ended = true
        waiting?.resume()
        waiting = nil
    }
}

/// Polls `condition` for up to five seconds.
private func eventually(_ condition: @Sendable () async -> Bool) async -> Bool {
    for _ in 0..<500 {
        if await condition() { return true }
        try? await Task.sleep(for: .milliseconds(10))
    }
    return false
}

/// An app connection to the proxy, open and idle: it sends nothing, so
/// the proxy's read of it stays pending.
private func connect(port: UInt16) async -> NWConnection {
    let connection = NWConnection(
        host: "127.0.0.1", port: NWEndpoint.Port(rawValue: port)!, using: .tcp
    )
    await withCheckedContinuation { (continuation: CheckedContinuation<Void, Never>) in
        connection.stateUpdateHandler = { state in
            if case .ready = state {
                connection.stateUpdateHandler = nil
                continuation.resume()
            }
        }
        connection.start(queue: .global())
    }
    return connection
}

/// Whether the proxy closed `connection`: its next read ends.
private func closed(_ connection: NWConnection) async -> Bool {
    await withCheckedContinuation { continuation in
        connection.receive(minimumIncompleteLength: 1, maximumLength: 16) { data, _, complete, error in
            continuation.resume(returning: data == nil && (complete || error != nil))
        }
    }
}

@Suite(.timeLimit(.minutes(1)))
struct RelayProxyTests {
    private static let record = RelayRecord(
        relays: [RelayEndpoint("https://a.example.org")!, RelayEndpoint("https://b.example.org")!],
        route: Data([1]), identity: Data([2]), dialKey: Data([3]), tunnelKey: Data([4])
    )

    @Test func refreshingRankingsKeepsTheLiveSocketAndUpdatesTheNextDial() async throws {
        let live = WaitingSession()
        let next = WaitingSession()
        let proxy = try RelayProxy(carrying: { live })
        let port = try await proxy.start()
        defer { proxy.stop() }
        let first = await connect(port: port)
        defer { first.cancel() }
        try #require(await eventually { await proxy.sessions() == 1 })

        let old = Self.record
        let info = API.RelayInfo(
            identity: Base64URL.encode(old.identity), relays: old.relays.reversed().map(\.description),
            route: Base64URL.encode(old.route), rttMs: ["https://b.example.org": 12],
            labels: ["https://b.example.org": RelayLabel(name: "West")]
        )
        let updated = try #require(old.refreshed(with: info))
        let kept = proxy.refresh(from: old, to: updated) { record in
            #expect(record == updated)
            return next
        }
        try #require(kept)
        let second = await connect(port: port)
        defer { second.cancel() }
        first.send(content: Data([1]), completion: .idempotent)
        second.send(content: Data([2]), completion: .idempotent)
        #expect(await eventually { await live.sent == Data([1]) })
        #expect(await eventually { await next.sent == Data([2]) })
        #expect(await proxy.sessions() == 2)
    }

    @Test func aLatencySpikeAloneKeepsTheProxy() throws {
        let proxy = try RelayProxy(carrying: { WaitingSession() })
        defer { proxy.stop() }
        var old = Self.record
        let endpoint = old.relays[0].description
        old.listenerRtt = [endpoint: 35]
        let info = API.RelayInfo(
            identity: Base64URL.encode(old.identity), relays: old.relays.map(\.description),
            route: Base64URL.encode(old.route), rttMs: [endpoint: 178]
        )
        let updated = try #require(old.refreshed(with: info))
        #expect(proxy.refresh(from: old, to: updated, dialing: RelayDialing()))
    }

    @Test func changingKeysRouteOrEndpointsRequiresProxyReplacement() throws {
        let proxy = try RelayProxy(carrying: { WaitingSession() })
        defer { proxy.stop() }
        let old = Self.record
        for key in [\RelayRecord.route, \.identity, \.dialKey, \.tunnelKey] {
            var changed = old
            changed[keyPath: key] = Data([5])
            #expect(!proxy.refresh(from: old, to: changed, dialing: RelayDialing()))
        }
        var fewer = old
        fewer.relays.removeLast()
        #expect(!proxy.refresh(from: old, to: fewer, dialing: RelayDialing()))
        #expect(!proxy.refresh(from: old, to: nil, dialing: RelayDialing()))
    }

    @Test func aDroppedRelayEndsTheConnectionAndFreesItsSlot() async throws {
        let session = WaitingSession()
        let proxy = try RelayProxy(carrying: { session })
        let port = try await proxy.start()
        defer { proxy.stop() }
        let app = await connect(port: port)
        #expect(await eventually { await proxy.sessions() == 1 })

        // The relay drops while the proxy waits on the app's next bytes.
        await session.drop()

        #expect(await closed(app))
        #expect(await eventually { await proxy.sessions() == 0 })
        #expect(await session.closed)
    }

    @Test func peerCloseLeavesTheAppAbleToSend() async throws {
        let session = WaitingSession()
        let proxy = try RelayProxy(carrying: { session })
        let port = try await proxy.start()
        defer { proxy.stop() }
        let app = await connect(port: port)
        await session.peerClose()
        #expect(await closed(app))
        app.send(content: Data([7]), contentContext: .finalMessage, isComplete: true, completion: .idempotent)
        #expect(await eventually { await session.sentClose })
        #expect(await session.sent == Data([7]))
        #expect(await eventually { await proxy.sessions() == 0 })
    }

    @Test func localEOFStillDeliversTheEntireReplyBeforeCleanEOF() async throws {
        let session = WaitingSession()
        let proxy = try RelayProxy(carrying: { session })
        let port = try await proxy.start()
        defer { proxy.stop() }
        let app = await connect(port: port)
        defer { app.cancel() }

        let request = Data("request".utf8)
        app.send(content: request, contentContext: .finalMessage, isComplete: true, completion: .idempotent)
        try #require(await eventually { await session.sentClose })
        #expect(await session.sent == request)

        // Only make the reply available after the proxy has forwarded local EOF.
        let first = Data("first part".utf8)
        let last = Data(" and last part".utf8)
        await session.peerClose(after: [first, last])

        // Bound a missing FIN and distinguish it from a clean end of stream.
        let deadline = Task {
            try await Task.sleep(for: .seconds(5))
            app.cancel()
        }
        defer { deadline.cancel() }
        var received = Data()
        while true {
            let (bytes, complete): (Data?, Bool) = try await withCheckedThrowingContinuation { continuation in
                app.receive(minimumIncompleteLength: 1, maximumLength: 8) { data, _, complete, error in
                    if let error { continuation.resume(throwing: error) }
                    else { continuation.resume(returning: (data, complete)) }
                }
            }
            if let bytes { received.append(bytes) }
            if complete { break }
        }
        #expect(received == first + last)
        #expect(await eventually { await proxy.sessions() == 0 })
        #expect(await session.closed)
    }

    @Test func stoppingAfterLocalEOFStillWakesTheRelayReader() async throws {
        let session = WaitingSession()
        let proxy = try RelayProxy(carrying: { session })
        let port = try await proxy.start()
        let app = await connect(port: port)
        app.send(content: nil, contentContext: .finalMessage, isComplete: true, completion: .idempotent)
        #expect(await eventually { await session.sentClose })
        #expect(await !session.closed)
        proxy.stop()
        #expect(await eventually { await proxy.sessions() == 0 })
    }

    @Test func stoppingClosesTheConnectionsCarried() async throws {
        let session = WaitingSession()
        let proxy = try RelayProxy(carrying: { session })
        let port = try await proxy.start()
        let app = await connect(port: port)
        #expect(await eventually { await proxy.sessions() == 1 })

        proxy.stop()

        #expect(await closed(app))
        #expect(await eventually { await session.closed })
        #expect(await eventually { await proxy.sessions() == 0 })
    }

    @Test func noMoreThanTheRelaysLimitAreCarriedAtOnce() async throws {
        let proxy = try RelayProxy(carrying: { WaitingSession(replyToClose: true) })
        let port = try await proxy.start()
        defer { proxy.stop() }
        var apps: [NWConnection] = []
        for _ in 0..<RelayProxy.maxSessions { apps.append(await connect(port: port)) }
        #expect(await eventually { await proxy.sessions() == RelayProxy.maxSessions })
        let refused = await connect(port: port)
        #expect(await closed(refused))
        #expect(await proxy.sessions() == RelayProxy.maxSessions)
        for app in apps { app.cancel() }
        #expect(await eventually { await proxy.sessions() == 0 })
    }

    @Test func stoppingBeforeStartCompletesThrowsCancellation() async throws {
        let proxy = try RelayProxy(carrying: { WaitingSession() })
        proxy.stop()
        await #expect(throws: CancellationError.self) {
            _ = try await proxy.start()
        }
    }
}
