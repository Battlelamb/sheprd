import Foundation

/// How a computer is reached right now.
public enum LinkStatus: Codable, Hashable, Sendable {
    case connecting
    case online(origin: String)
    /// Nothing answered, or the connection dropped; it retries by itself
    /// and stays offline until a retry gets through.
    case offline(reason: String)
    case relayBanned(RelayEndpoint)
    /// The computer no longer knows this phone: unpaired or revoked there.
    case revoked
    /// The computer's Sheprd has no live API for this app: update Sheprd
    /// there. It keeps retrying, so an update is picked up by itself.
    case outdated

    /// A reconnect attempt does not change what the person last saw until
    /// the computer answers or the attempt fails.
    public func presented(lastKnown: LinkStatus?) -> LinkStatus {
        if case .connecting = self, let lastKnown, lastKnown != .connecting { return lastKnown }
        return self
    }
}

/// What a link reports: its status, and what its socket says.
public enum LinkUpdate: Hashable, Sendable {
    case status(LinkStatus)
    case event(LiveEvent)
    /// Why each address failed, once as the link goes offline: the status
    /// keeps a short reason for the screen, and a retry says the same again.
    case unreachable([String])
    /// How one address fares in the current race, as it happens.
    case attempt(origin: String, AddressAttempt)
}

/// Failures the I/O closures report that change what the link does next.
public enum LinkError: Error, Hashable, Sendable {
    /// The computer refused this device: stop and say so.
    case unauthorized
    /// An address answered as another computer.
    case wrongComputer
    /// The computer answered, but has no live socket for this app.
    case outdated
}

/// An open live socket.
public struct LiveConnection: Sendable {
    public var events: AsyncThrowingStream<LiveEvent, Error>
    public var send: @Sendable (LiveRequest) async throws -> Void
    public var close: @Sendable () -> Void

    public init(
        events: AsyncThrowingStream<LiveEvent, Error>,
        send: @escaping @Sendable (LiveRequest) async throws -> Void,
        close: @escaping @Sendable () -> Void
    ) {
        self.events = events
        self.send = send
        self.close = close
    }
}

/// The network a link uses, injected so the link's logic is tested
/// without one.
public struct LinkIO: Sendable {
    /// The fingerprint the computer at `origin` reports (`/api/ping`).
    public var ping: @Sendable (_ origin: String) async throws -> String
    /// A bearer token from `origin`, signed with the device key.
    public var session: @Sendable (_ origin: String) async throws -> String
    public var connect: @Sendable (_ origin: String, _ token: String) async throws -> LiveConnection
    /// Checks the relays for an explicit address ban after all paths failed.
    public var bannedRelay: @Sendable () async -> RelayEndpoint? = { nil }
    public var sleep: @Sendable (Duration) async throws -> Void

    public init(
        ping: @escaping @Sendable (String) async throws -> String,
        session: @escaping @Sendable (String) async throws -> String,
        connect: @escaping @Sendable (String, String) async throws -> LiveConnection,
        sleep: @escaping @Sendable (Duration) async throws -> Void = { try await Task.sleep(for: $0) }
    ) {
        self.ping = ping
        self.session = session
        self.connect = connect
        self.sleep = sleep
    }
}

/// One paired computer's live connection: races its addresses, keeps a
/// socket open, resubscribes what the phone watches after every reconnect
/// (chats from the cursor they reached), drops a chat's changes that skip
/// ahead and asks again, and backs off while nothing answers.
public actor ComputerLink {
    public nonisolated let updates: AsyncStream<LinkUpdate>
    private let continuation: AsyncStream<LinkUpdate>.Continuation
    private let fingerprint: String
    private var origins: [String]
    private let io: LinkIO
    /// What the phone watches, and for chats the cursor it holds.
    private var watched: [LiveView: Cursor?] = [:]
    /// The size each watched terminal asked for, sent again on reconnect.
    private var sizes: [LiveView: TermSize] = [:]
    /// The chats watched while no screen shows them, so again on reconnect.
    private var background: Set<LiveView> = []
    /// Terminals followed as raw output, by pane: the windows that share
    /// each one's attach, made again on reconnect.
    private var byteStreams: [String: TermByteStream] = [:]
    /// Whether agents on the computer may drive the app, once its person
    /// has turned the switch on at all: `nil` sends nothing, as an older
    /// computer would answer an error.
    private var agentControl: Bool?
    private var connection: LiveConnection?
    /// The address `connection` is open at, and since when.
    private var connected: String?
    private var connectedAt: ContinuousClock.Instant?
    private var runner: Task<Void, Never>?
    private var banCheck: Task<Void, Never>?
    private var banCheckID = 0
    private var confirmedBan: RelayEndpoint?
    private var wake: CheckedContinuation<Void, Never>?
    private var attempt = 0
    private var pauseID = 0
    /// A network change that came while no pause was running skips the next.
    private var retryNow = false

    /// How long addresses wait for the one before them in a race.
    public static let stagger: Duration = .milliseconds(250)
    /// The longest wait between attempts.
    public static let maxBackoff: Duration = .seconds(30)

    public init(fingerprint: String, origins: [String], io: LinkIO) {
        (updates, continuation) = AsyncStream.makeStream(bufferingPolicy: .bufferingNewest(256))
        self.fingerprint = Self.normalized(fingerprint)
        self.origins = origins
        self.io = io
    }

    public func start() {
        guard runner == nil else { return }
        runner = Task { await run() }
    }

    public func stop() {
        cancelBanCheck()
        confirmedBan = nil
        runner?.cancel()
        runner = nil
        connection?.close()
        connection = nil
        wakeUp()
        for pane in Array(byteStreams.keys) { endBytes(pane: pane) }
        continuation.finish()
    }

    /// Watches `view`; for a chat, `since` is the cursor of the cached
    /// transcript, so an unchanged chat costs no snapshot, and
    /// `background` says no screen shows it (`LiveRequest.subscribe`).
    /// Watching a terminal followed as bytes ends that stream: the
    /// computer's `subscribe` replaces its `term_attach`, so a reconnect
    /// asks for one of them only.
    public func watch(_ view: LiveView, since: Cursor? = nil, size: TermSize? = nil, background: Bool = false) async {
        if case let .term(pane) = view {
            endBytes(pane: pane)
        }
        watched[view] = .some(since)
        sizes[view] = size
        if background { self.background.insert(view) } else { self.background.remove(view) }
        try? await connection?.send(.subscribe(view, since: since, size: size, background: background))
    }

    /// Scrolls a watched terminal, or one followed as bytes; dropped while
    /// the link is down, as a scroll is only worth anything while the
    /// person watches.
    public func scroll(pane: String, lines: Int) async {
        guard lines != 0, watched[.term(pane: pane)] != nil || byteStreams[pane] != nil else { return }
        try? await connection?.send(.termScroll(pane: pane, lines: lines))
    }

    /// Follows `pane` as raw output at `size` (`term_attach`) for `reader`,
    /// one window's emulator, which shares the pane's one attach with any
    /// other window's (`TermByteStream`). Its `term_bytes` go to the stream
    /// returned and not to `updates`; apply each, then `ackBytes` its `seq`.
    /// It starts with a `reset` paint, as every reconnect does and every
    /// window that joins, for all of them. Ask only a computer whose home
    /// `streamsTermBytes`. It replaces a `watch` of the pane's screen, as
    /// the computer does.
    public func attachBytes(pane: String, size: TermSize, reader: UUID) async -> AsyncStream<TermPaneEvent> {
        let screen = LiveView.term(pane: pane)
        if watched.removeValue(forKey: screen) != nil {
            sizes[screen] = nil
            background.remove(screen)
        }
        let (events, continuation) = AsyncStream.makeStream(of: TermPaneEvent.self)
        byteStreams[pane, default: TermByteStream()].join(reader, size: size, continuation: continuation)
        // A window that lets go of its stream detaches.
        continuation.onTermination = { [weak self] _ in
            Task { await self?.detachBytes(pane: pane, reader: reader) }
        }
        await sendAttach(pane: pane)
        return events
    }

    /// `reader`'s room changed. The computer paints the terminal afresh when
    /// that changes the size its windows share.
    public func resizeBytes(pane: String, size: TermSize, reader: UUID) async {
        guard byteStreams[pane]?.resize(reader, to: size) == true else { return }
        await sendAttach(pane: pane)
    }

    /// Says `reader` applied the bytes through `seq`; the computer hears it,
    /// and may send more, once every window has. Dropped while the link is
    /// down, as a reconnect starts over.
    public func ackBytes(pane: String, seq: UInt64, reader: UUID) async {
        byteStreams[pane]?.applied(reader, through: seq)
        await sendAck(pane: pane)
    }

    /// `reader` stops following `pane` as bytes, which ends its stream; the
    /// computer stops with the last window, and sizes the terminal for the
    /// others until then.
    public func detachBytes(pane: String, reader: UUID) async {
        guard let size = byteStreams[pane]?.size, byteStreams[pane]?.leave(reader) == true else { return }
        guard let stream = byteStreams[pane], !stream.isEmpty else {
            byteStreams[pane] = nil
            try? await connection?.send(.termDetach(pane: pane))
            return
        }
        // Credit first: a computer waiting for this window's must not go on
        // waiting.
        let resized = stream.size != size
        await sendAck(pane: pane)
        if resized { await sendAttach(pane: pane) }
    }

    /// Attaches `pane`, or attached already, resizes and paints it afresh.
    private func sendAttach(pane: String) async {
        guard let size = byteStreams[pane]?.size else { return }
        try? await connection?.send(.termAttach(pane: pane, size: size))
    }

    private func sendAck(pane: String) async {
        guard connection != nil, let seq = byteStreams[pane]?.dueAck() else { return }
        try? await connection?.send(.termAck(pane: pane, seq: seq))
    }

    /// Ends `pane`'s byte stream for every window, with `event` when the
    /// computer has stopped it.
    private func endBytes(pane: String, with event: TermPaneEvent? = nil) {
        guard var stream = byteStreams.removeValue(forKey: pane) else { return }
        stream.end(with: event)
    }

    public func unwatch(_ view: LiveView) async {
        guard watched.removeValue(forKey: view) != nil else { return }
        sizes[view] = nil
        background.remove(view)
        try? await connection?.send(.unsubscribe(view))
    }

    /// Tells the computer whether its agents may drive the app (`drive`),
    /// now and after every reconnect while allowed. A socket starts not
    /// allowed, so a reconnect says nothing while it is off.
    public func setAgentControl(_ allowed: Bool) async {
        guard agentControl != allowed else { return }
        let sent = agentControl != nil || allowed
        agentControl = allowed
        if sent { try? await connection?.send(.agentControl(allowed: allowed)) }
    }

    /// Answers the computer's `drive` numbered `id`; dropped while the
    /// link is down, as the computer stopped waiting with the socket.
    public func reply(id: UInt64, outcome: AgentOutcome) async {
        try? await connection?.send(.driven(id: id, outcome: outcome))
    }

    /// The network changed: stop waiting and try every address again.
    public func networkChanged() {
        attempt = 0
        cancelBanCheck()
        if wake == nil { retryNow = true }
        wakeUp()
    }

    /// Asked to reconnect, as an agent's `sheprd phone retry` does: leaves
    /// an open socket, which can look open over a path that stopped
    /// carrying traffic, and tries every address again now.
    public func restart() {
        guard let connection else { return networkChanged() }
        attempt = 0
        retryNow = true
        connection.close()
    }

    /// A call to `origin` that began at `started` got no answer. A socket
    /// over a path that stopped carrying traffic can look open for a minute
    /// or more, so this leaves it and tries every address again. A failure
    /// at an address the link already left changes nothing, and neither
    /// does a call older than this socket, even at the same address: it
    /// used the path the link has already recovered from.
    public func pathFailed(_ origin: String, started: ContinuousClock.Instant) {
        guard let connection, origin == connected, let connectedAt, started >= connectedAt else { return }
        attempt = 0
        retryNow = true
        connection.close()
    }

    public func updateOrigins(_ origins: [String]) {
        self.origins = origins
    }

    private func run() async {
        // Once offline, a retry stays offline until it gets through, so
        // what the phone shows does not flicker with every attempt.
        var offline = false
        // Apart from `offline`: a socket that drops is offline before its
        // first race, and that race's failures are the ones worth reporting.
        var reported = false
        while !Task.isCancelled {
            if !offline { continuation.yield(.status(.connecting)) }
            do {
                let race = await race()
                guard let origin = race.found else {
                    if !reported { continuation.yield(.unreachable(race.failures)) }
                    reported = true
                    guard !Task.isCancelled else { return }
                    let reason = "No address answered (\(origins.count) tried)"
                    startBanCheck(offlineReason: reason)
                    if let relay = confirmedBan {
                        continuation.yield(.status(.relayBanned(relay)))
                    } else {
                        continuation.yield(.status(.offline(reason: reason)))
                    }
                    offline = true
                    await pause()
                    continue
                }
                cancelBanCheck()
                confirmedBan = nil
                let token = try await io.session(origin)
                let opened = try await io.connect(origin, token)
                connection = opened
                connected = origin
                connectedAt = .now
                attempt = 0
                retryNow = false
                offline = false
                reported = false
                continuation.yield(.status(.online(origin: origin)))
                for (view, since) in watched {
                    try await opened.send(.subscribe(view, since: since, size: sizes[view], background: background.contains(view)))
                }
                for pane in Array(byteStreams.keys) {
                    byteStreams[pane]?.restart()
                    guard let size = byteStreams[pane]?.size else { continue }
                    try await opened.send(.termAttach(pane: pane, size: size))
                }
                if agentControl == true { try await opened.send(.agentControl(allowed: true)) }
                let ending = try await follow(opened)
                connection = nil
                opened.close()
                if ending == .revoked {
                    continuation.yield(.status(.revoked))
                    return
                }
                // An expired session reconnects at once with a new token.
                if ending == .expired { continue }
                throw Offline(reason: "The connection closed")
            } catch LinkError.unauthorized {
                continuation.yield(.status(.revoked))
                return
            } catch LinkError.outdated {
                connection = nil
                guard !Task.isCancelled else { return }
                continuation.yield(.status(.outdated))
                offline = true
                await pause()
            } catch {
                connection = nil
                guard !Task.isCancelled else { return }
                let reason = (error as? Offline)?.reason ?? "The connection failed"
                continuation.yield(.status(.offline(reason: reason)))
                offline = true
                await pause()
            }
        }
    }

    private struct Offline: Error {
        let reason: String
    }

    private enum Ending { case closed, expired, revoked }

    /// Passes events on until the socket ends; keeps chat cursors.
    private func follow(_ opened: LiveConnection) async throws -> Ending {
        for try await event in opened.events {
            switch event {
            case let .bye(reason):
                return reason == "revoked" ? .revoked : .expired
            case let .chatSnapshot(snapshot):
                if watched[.chat(pane: snapshot.pane)] != nil {
                    watched[.chat(pane: snapshot.pane)] = .some(snapshot.cursor)
                }
            case let .chatResumed(pane, cursor, _):
                if watched[.chat(pane: pane)] != nil { watched[.chat(pane: pane)] = .some(cursor) }
            case let .chatChanges(pane, changes):
                let view = LiveView.chat(pane: pane)
                guard let held = watched[view], let last = changes.last else { continue }
                if let held, let first = changes.first, !held.isFollowed(by: first.cursor) {
                    // A gap: what follows does not apply to what the phone
                    // holds. Ask again from where it is.
                    try await opened.send(.subscribe(view, since: held, background: background.contains(view)))
                    continue
                }
                watched[view] = .some(last.cursor)
            case let .termBytes(bytes):
                // A busy terminal's bytes stay off `updates`, which every
                // screen shares.
                byteStreams[bytes.pane]?.deliver(bytes)
                await sendAck(pane: bytes.pane)
                continue
            case let .termUnsupported(pane):
                endBytes(pane: pane, with: .unsupported)
            case let .refused(.term(pane), message) where byteStreams[pane] != nil:
                endBytes(pane: pane, with: .ended(message))
                // Ended here, so stopped there too, whatever the refusal.
                try await opened.send(.termDetach(pane: pane))
            case let .reload(.term(pane)) where byteStreams[pane] != nil:
                // Attached again: a terminal gone answers with a refusal.
                if let size = byteStreams[pane]?.size {
                    try await opened.send(.termAttach(pane: pane, size: size))
                }
            case let .reload(view):
                if watched[view] != nil {
                    watched[view] = .some(nil)
                    try await opened.send(.subscribe(view, since: nil, size: sizes[view], background: background.contains(view)))
                }
                // Passed on as well, so the phone's log shows a view that
                // keeps reloading.
            default:
                break
            }
            continuation.yield(.event(event))
        }
        return .closed
    }

    /// The first address that answers as this computer, trying them in
    /// order with a short head start each, and how the others failed.
    private func race() async -> (found: String?, failures: [String]) {
        let candidates = origins
        let io = io
        let fingerprint = fingerprint
        let continuation = continuation
        for origin in candidates { continuation.yield(.attempt(origin: origin, .trying)) }
        return await withTaskGroup(of: Probe.self) { group in
            for (index, origin) in candidates.enumerated() {
                group.addTask {
                    if index > 0 { try? await io.sleep(Self.stagger * index) }
                    guard !Task.isCancelled else { return .failed("\(origin): cancelled") }
                    let started = ContinuousClock.now
                    do {
                        let answer = try await io.ping(origin)
                        guard Self.normalized(answer) == fingerprint else {
                            continuation.yield(.attempt(origin: origin, .failed(AddressAttempt.anotherComputer)))
                            return .failed("\(origin): another computer answered")
                        }
                        continuation.yield(.attempt(origin: origin, .answered))
                        return .found(origin)
                    } catch {
                        // Lost the race to another address: nothing to say.
                        if !Task.isCancelled {
                            continuation.yield(.attempt(origin: origin, .failed(AddressAttempt.reason(error))))
                        }
                        let summary = PathFailure.summary(error, after: ContinuousClock.now - started)
                        return .failed("\(origin): \(summary)")
                    }
                }
            }
            var failures: [String] = []
            for await probe in group {
                switch probe {
                case let .found(origin):
                    group.cancelAll()
                    return (origin, failures)
                case let .failed(failure):
                    failures.append(failure)
                }
            }
            return (nil, failures)
        }
    }

    private enum Probe: Sendable {
        case found(String)
        case failed(String)
    }

    /// Waits 1, 1.5, 2.25… seconds up to the cap, or until woken.
    private func pause() async {
        if retryNow {
            retryNow = false
            return
        }
        let delay = Self.backoff(attempt: attempt)
        attempt += 1
        pauseID += 1
        let id = pauseID
        let io = io
        await withCheckedContinuation { (resume: CheckedContinuation<Void, Never>) in
            wake = resume
            Task {
                try? await io.sleep(delay)
                self.wakeUp(id)
            }
        }
    }

    /// Ends the current pause; a sleep that outlived its pause wakes nothing.
    private func wakeUp(_ id: Int? = nil) {
        if let id, id != pauseID { return }
        wake?.resume()
        wake = nil
    }

    /// Checks relays for an explicit address ban without holding up retries.
    private func startBanCheck(offlineReason: String) {
        guard banCheck == nil else { return }
        banCheckID += 1
        let id = banCheckID
        let check = io.bannedRelay
        banCheck = Task {
            let relay = await check()
            self.finishBanCheck(id: id, relay: relay, offlineReason: offlineReason)
        }
    }

    private func finishBanCheck(id: Int, relay: RelayEndpoint?, offlineReason: String) {
        guard id == banCheckID, !Task.isCancelled, runner != nil, connection == nil else { return }
        banCheck = nil
        if let relay {
            if confirmedBan != relay {
                confirmedBan = relay
                continuation.yield(.status(.relayBanned(relay)))
            }
        } else if confirmedBan != nil {
            confirmedBan = nil
            continuation.yield(.status(.offline(reason: offlineReason)))
        }
    }

    private func cancelBanCheck() {
        banCheck?.cancel()
        banCheck = nil
        banCheckID += 1
    }

    /// A fingerprint as hex digits alone: `/api/ping` writes it with colons.
    static func normalized(_ fingerprint: String) -> String {
        fingerprint.uppercased().filter { $0 != ":" }
    }

    /// The wait after `attempt` failures in a row.
    public static func backoff(attempt: Int) -> Duration {
        .milliseconds(Int(min(pow(1.5, Double(attempt)), Double(maxBackoff.components.seconds)) * 1000))
    }
}
