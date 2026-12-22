import Foundation
import Network
import SheprdRemoteCore
import SheprdTunnel

/// Lets the app's own HTTP and WebSocket code reach a computer through a
/// relay unchanged: a listener on this device's loopback interface, where
/// each connection the app opens becomes one `RelaySession` to the
/// computer, bytes carried both ways. Everything that leaves the device is
/// inside the tunnel.
///
/// Another process on this device can connect to a loopback port too; it
/// then reaches the computer's TLS, where everything but its open pairing
/// and ping routes still needs the phone's bearer token. It could hold
/// sessions, so the proxy carries at most `maxSessions` at once, the
/// relay's limit per dial key, and refuses the rest.
public final class RelayProxy: @unchecked Sendable {
    public typealias Open = @Sendable () async throws -> RelaySession
    typealias OpenCarried = @Sendable () async throws -> any RelayCarried

    /// Sessions at once: the relay allows four per dial key.
    public static let maxSessions = 4

    private let listener: NWListener
    /// Read and replaced on `queue`. Each accepted connection keeps its own snapshot.
    private var open: OpenCarried
    private let queue = DispatchQueue(label: "sheprd.relay.proxy")
    /// The connections carried now, at most `maxSessions`; touched on
    /// `queue` only.
    private var connections: [ObjectIdentifier: (NWConnection, Task<Void, Never>)] = [:]
    /// Set by `stop`, on `queue`: nothing is carried after.
    private var stopped = false

    /// A proxy that opens a session with `open` for each connection.
    public convenience init(open: @escaping Open) throws {
        try self.init(carrying: { try await open() })
    }

    init(carrying open: @escaping OpenCarried) throws {
        let parameters = NWParameters.tcp
        parameters.requiredInterfaceType = .loopback
        parameters.requiredLocalEndpoint = NWEndpoint.hostPort(host: "127.0.0.1", port: .any)
        listener = try NWListener(using: parameters)
        self.open = open
    }

    /// Starts listening; the port to send the app's requests to, once
    /// ready.
    public func start() async throws -> UInt16 {
        try await withCheckedThrowingContinuation { (continuation: CheckedContinuation<UInt16, Error>) in
            let once = Once()
            queue.async { [weak self] in
                guard let self, !self.stopped else {
                    if once.claim() { continuation.resume(throwing: CancellationError()) }
                    return
                }
                self.listener.stateUpdateHandler = { [listener = self.listener] state in
                    switch state {
                    case .ready:
                        guard let port = listener.port?.rawValue else {
                            if once.claim() { continuation.resume(throwing: CancellationError()) }
                            return
                        }
                        if once.claim() { continuation.resume(returning: port) }
                    case let .failed(error):
                        if once.claim() { continuation.resume(throwing: error) }
                    case .cancelled:
                        if once.claim() { continuation.resume(throwing: CancellationError()) }
                    default:
                        break
                    }
                }
                self.listener.newConnectionHandler = { [weak self] connection in
                    self?.serve(connection)
                }
                self.listener.start(queue: self.queue)
            }
        }
    }

    /// Apply new rankings to future connections without dropping the live
    /// socket that triggered the refresh. A route, trust or endpoint change
    /// requires the caller to replace the proxy instead.
    public func refresh(from old: RelayRecord?, to new: RelayRecord?, dialing: RelayDialing) -> Bool {
        refresh(from: old, to: new) { try await $0.open(dialing) }
    }

    func refresh(
        from old: RelayRecord?, to new: RelayRecord?,
        open: @escaping @Sendable (RelayRecord) async throws -> any RelayCarried
    ) -> Bool {
        guard let old, let new, old.route == new.route, old.identity == new.identity,
              old.dialKey == new.dialKey, old.tunnelKey == new.tunnelKey,
              Set(old.relays) == Set(new.relays)
        else { return false }
        queue.async {
            self.open = { try await open(new) }
        }
        return true
    }

    /// Stops listening and ends every session carried: cancelling a
    /// connection ends its two directions, which closes its session.
    public func stop() {
        listener.cancel()
        queue.async {
            self.stopped = true
            for (connection, task) in self.connections.values {
                connection.cancel()
                task.cancel()
            }
        }
    }

    /// Sessions carried now.
    public func sessions() async -> Int {
        await withCheckedContinuation { continuation in
            queue.async { continuation.resume(returning: self.connections.count) }
        }
    }

    /// Runs on `queue`, as the listener's handler does.
    private func serve(_ connection: NWConnection) {
        guard !stopped, connections.count < Self.maxSessions else {
            connection.cancel()
            return
        }
        let id = ObjectIdentifier(connection)
        connection.start(queue: queue)
        let open = open
        let task = Task {
            defer { queue.async { self.connections[id] = nil } }
            guard let session = try? await open() else {
                connection.cancel()
                return
            }
            await withTaskCancellationHandler {
                await Self.carry(connection, session)
            } onCancel: {
                // The TCP reader may already have finished after local EOF.
                Task { await session.abort() }
            }
        }
        connections[id] = (connection, task)
    }

    /// A clean EOF ends only that direction. On failure wake both pending
    /// reads at their source, since task cancellation alone does not.
    private static func carry(_ connection: NWConnection, _ session: any RelayCarried) async {
        await withThrowingTaskGroup(of: Void.self) { group in
            group.addTask { try await upstream(connection, session) }
            group.addTask { try await downstream(session, connection) }
            do {
                while try await group.next() != nil {}
                await session.close()
                connection.cancel()
            } catch {
                connection.forceCancel()
                await session.abort()
            }
        }
    }

    /// What the app writes goes to the computer.
    private static func upstream(_ connection: NWConnection, _ session: any RelayCarried) async throws {
        while true {
            let (data, complete) = try await receive(connection)
            if let data, !data.isEmpty { try await session.send(data) }
            if complete {
                try await session.finishSending()
                return
            }
        }
    }

    /// What the computer sends goes to the app.
    private static func downstream(_ session: any RelayCarried, _ connection: NWConnection) async throws {
        while true {
            let data = try await session.receive()
            let context: NWConnection.ContentContext = data == nil ? .finalMessage : .defaultMessage
            try await withCheckedThrowingContinuation { (continuation: CheckedContinuation<Void, Error>) in
                connection.send(content: data, contentContext: context, isComplete: true, completion: .contentProcessed { error in
                    if let error { continuation.resume(throwing: error) } else { continuation.resume() }
                })
            }
            if data == nil { return }
        }
    }

    private static func receive(_ connection: NWConnection) async throws -> (Data?, Bool) {
        try await withCheckedThrowingContinuation { continuation in
            connection.receive(minimumIncompleteLength: 1, maximumLength: Tunnel.Transport.maxData) { data, _, complete, error in
                if let error { continuation.resume(throwing: error) }
                else { continuation.resume(returning: (data, complete)) }
            }
        }
    }
}

/// What the proxy carries a connection over: a `RelaySession`, or a test's
/// stand-in for one, which needs no relay.
protocol RelayCarried: Sendable {
    func send(_ data: Data) async throws
    func receive() async throws -> Data?
    func finishSending() async throws
    func abort() async
    func close() async
}

extension RelaySession: RelayCarried {}

/// Resumes a continuation once, whatever the listener reports after.
private final class Once: @unchecked Sendable {
    private var done = false
    private let lock = NSLock()

    func claim() -> Bool {
        lock.lock()
        defer { lock.unlock() }
        if done { return false }
        done = true
        return true
    }
}
