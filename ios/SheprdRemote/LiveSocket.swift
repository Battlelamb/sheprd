import Foundation
import SheprdRemoteCore
import os

/// `ComputerLink`'s network for one paired computer: pings, sessions from
/// the device key, and the live socket over the pinned session.
private let log = Logger(subsystem: "so.pen.herdr.remote", category: "live")

enum LiveSocket {
    /// How often the socket checks that its path still carries traffic,
    /// and how long a pong may take before the address is asked directly
    /// (`LiveKeepalive`). A socket over a dead path otherwise looks open
    /// for a minute or more, and sends hang on it meanwhile.
    private static let keepaliveInterval: Duration = .seconds(10)
    private static let pongLimit: Duration = .seconds(5)

    static func io(for computer: Computer, sessions: Sessions) -> LinkIO {
        LinkIO(
            ping: { origin in
                try await RemoteClient(origin: origin, fingerprint: computer.fingerprint).fingerprint()
            },
            session: { origin in
                try await sessions.token(for: computer, at: origin)
            },
            connect: { origin, token in
                let client = RemoteClient(origin: origin, fingerprint: computer.fingerprint)
                return try await open(client.live(bearer: token), client: client, computer: computer, sessions: sessions)
            }
        )
    }

    private static func open(
        _ task: URLSessionWebSocketTask,
        client: RemoteClient,
        computer: Computer,
        sessions: Sessions
    ) async throws -> LiveConnection {
        task.resume()
        // A socket counts as open once its handshake is done, so a daemon
        // that refuses it never shows as online in between.
        do {
            try await firstCompletion { task.sendPing(pongReceiveHandler: $0) }
        } catch {
            task.cancel(with: .goingAway, reason: nil)
            switch (task.response as? HTTPURLResponse)?.statusCode {
            case 404: throw LinkError.outdated
            case 401: await sessions.forget(computer)
            default: break
            }
            throw error
        }
        let opened = ContinuousClock.now
        let events = AsyncThrowingStream<LiveEvent, Error> { continuation in
            let reader = Task {
                // Keeps the client, and so its session and pinning, alive
                // as long as the socket reads.
                _ = client
                do {
                    // The socket's one stream: binary frames inflate in order.
                    let inflater = try LiveInflater()
                    // Its home, which each `home_changes` builds on.
                    var home = LiveHome()
                    while !Task.isCancelled {
                        let data: Data
                        let received: Int
                        switch try await task.receive() {
                        case let .string(text):
                            data = Data(text.utf8)
                            received = data.count
                        // One that cannot be read breaks the stream: the
                        // socket ends, and the link connects again.
                        case let .data(frame):
                            data = try inflater.inflate(frame)
                            received = frame.count
                        @unknown default: continue
                        }
                        log.debug("received \(String(decoding: data.prefix(60), as: UTF8.self), privacy: .public)")
                        // A message a newer daemon adds is skipped, not fatal;
                        // a home change that cannot be applied ends the socket.
                        do {
                            let event = try home.event(from: data)
                            TermRecorder.shared.received(event, bytes: received)
                            continuation.yield(event)
                        } catch let lost as LiveHomeLost {
                            throw lost
                        } catch {
                            log.error("skipped a live message: \(String(describing: error), privacy: .public)")
                        }
                    }
                    continuation.finish()
                } catch {
                    let summary = PathFailure.summary(error, after: ContinuousClock.now - opened)
                    log.notice("socket at \(client.origin, privacy: .public) ended: \(summary, privacy: .public)")
                    if (task.response as? HTTPURLResponse)?.statusCode == 401 {
                        // The token expired between minting and use.
                        await sessions.forget(computer)
                    }
                    continuation.finish(throwing: error)
                }
            }
            let keepalive = Task {
                var health = LiveKeepalive()
                while !Task.isCancelled {
                    try? await Task.sleep(for: keepaliveInterval)
                    guard !Task.isCancelled else { return }
                    let finding = await health.check(
                        pong: { await completes(within: pongLimit) { task.sendPing(pongReceiveHandler: $0) } },
                        probe: { await client.ping() }
                    )
                    switch finding {
                    case .answered:
                        continue
                    case .busy:
                        log.notice("pong late at \(client.origin, privacy: .public), which still answers: keeping the socket")
                        continue
                    case .dead:
                        // A path that stopped carrying traffic: closing the
                        // socket ends the reader, and the link races again.
                        log.notice("socket pong deadline or address check failed at \(client.origin, privacy: .public): closing")
                        task.cancel(with: .goingAway, reason: nil)
                        return
                    }
                }
            }
            continuation.onTermination = { _ in
                keepalive.cancel()
                reader.cancel()
                task.cancel(with: .goingAway, reason: nil)
            }
        }
        return LiveConnection(
            events: events,
            send: { request in
                let data = try JSONEncoder().encode(request)
                log.debug("sending \(String(decoding: data, as: UTF8.self), privacy: .public)")
                try await task.send(.string(String(decoding: data, as: UTF8.self)))
            },
            close: { task.cancel(with: .goingAway, reason: nil) }
        )
    }
}
