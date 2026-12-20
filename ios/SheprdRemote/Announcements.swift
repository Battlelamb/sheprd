import Foundation
import Observation
import OSLog
import SheprdFleetLog

/// The maintainer's one message for every Sheprd user, pinned at the top
/// of Home until the person closes it (`https://sheprd.org/announcements.json`).
///
/// It is fetched on launch and each time the app comes to the front, at
/// most once an hour, off the main actor. Anything that goes wrong, from
/// the network to a missing or stale signature, shows nothing and is only
/// logged. The newest serial accepted and the newest closed message's place
/// are kept between launches (`AnnouncementMemory`). A message is taken down
/// when it expires, without waiting for another fetch.
@MainActor
@Observable
final class Announcements {
    /// The message Home shows, if any.
    private(set) var shown: Announcement.Message?

    /// The message just closed, which the toast offers to bring back.
    private(set) var closed: Announcement.Message?

    /// What was closed before `closed` was, which Undo puts back.
    @ObservationIgnored private var closedBefore: AnnouncementMemory.Closed?
    /// Takes `shown` down when it expires.
    @ObservationIgnored private var expiry: Task<Void, Never>?
    @ObservationIgnored private let clock: () -> Date

    @ObservationIgnored private(set) var memory: AnnouncementMemory
    @ObservationIgnored private var lastFetch: Date?
    @ObservationIgnored private var fetching = false
    @ObservationIgnored private let defaults: UserDefaults
    /// The demo shows a fixed sample and keeps nothing.
    @ObservationIgnored private let demo: Bool

    static let memoryKey = "announcementMemory"
    /// The least time between two fetches.
    static let interval: TimeInterval = 60 * 60
    private static let log = Logger(subsystem: "so.pen.herdr.remote", category: "announcements")

    init(defaults: UserDefaults = .standard, clock: @escaping () -> Date = { .now }) {
        self.defaults = defaults
        self.clock = clock
        // `-demo YES`: a fixed message, without the network, for screenshots.
        demo = defaults.bool(forKey: "demo")
        memory = defaults.data(forKey: Self.memoryKey)
            .flatMap { try? JSONDecoder().decode(AnnouncementMemory.self, from: $0) } ?? AnnouncementMemory()
    }

    /// Whether a fetch is due, an hour after the last.
    static func due(last: Date?, now: Date) -> Bool {
        last.map { now.timeIntervalSince($0) >= interval } ?? true
    }

    /// Fetches the file again if an hour has passed; the app calls it on
    /// launch and each time it comes to the front.
    func refresh(now: Date = .now) {
        if demo {
            if shown == nil, closed == nil, !defaults.bool(forKey: "hideDemoBar") { shown = Self.sample }
            return
        }
        // Back in front after it expired: take it down before anything else.
        takeDownIfExpired()
        guard !fetching, Self.due(last: lastFetch, now: now) else { return }
        fetching = true
        lastFetch = now
        let memory = memory
        let version = Bundle.main.object(forInfoDictionaryKey: "CFBundleShortVersionString") as? String ?? "0"
        Task.detached(priority: .utility) { [weak self] in
            let result: Result<Announcement, any Error>
            do {
                result = try await .success(AnnouncementDownload.fetch(memory: memory, version: version))
            } catch {
                result = .failure(error)
            }
            await self?.received(result)
        }
    }

    /// Takes a fetch's outcome: a newer serial is kept, and the message is
    /// shown unless it, or a newer one, was closed meanwhile, or it already
    /// expired. A failure shows nothing.
    func received(_ result: Result<Announcement, any Error>) {
        fetching = false
        switch result {
        case let .success(answer):
            memory.accept(serial: answer.serial)
            save()
            let now = clock()
            show(answer.message.flatMap { memory.hides($0) || $0.expired(at: now) ? nil : $0 })
        case let .failure(error):
            Self.log.info("No announcement: \(String(describing: error), privacy: .public)")
            show(nil)
        }
    }

    /// Closes the message shown, keeping its place, so the toast can undo it.
    func close() {
        guard let message = shown else { return }
        closedBefore = memory.closed
        memory.close(message)
        save()
        show(nil)
        closed = message
    }

    /// Opens the message just closed again. It shows only while nothing
    /// newer arrived meanwhile and it has not expired, so Undo never hides a
    /// newer message.
    func undo() {
        guard let message = closed else { return }
        memory.restore(closedBefore)
        save()
        closed = nil
        closedBefore = nil
        if shown == nil, !message.expired(at: clock()) { show(message) }
    }

    /// Puts the toast away, leaving the message closed.
    func forgetClosed() {
        closed = nil
        closedBefore = nil
    }

    /// Takes the shown message down if it has expired.
    func takeDownIfExpired() {
        if let message = shown, message.expired(at: clock()) { show(nil) }
    }

    /// Shows `message`, waking when it expires to take it down, so a phone
    /// left open does not keep showing it until the next fetch.
    private func show(_ message: Announcement.Message?) {
        guard message != shown else { return }
        shown = message
        expiry?.cancel()
        expiry = nil
        guard let message, message.expires != .max else { return }
        let seconds = Double(message.expires) - clock().timeIntervalSince1970
        guard seconds > 0 else {
            shown = nil
            return
        }
        expiry = Task { [weak self] in
            try? await Task.sleep(for: .seconds(seconds))
            guard !Task.isCancelled else { return }
            self?.takeDownIfExpired()
        }
    }

    private func save() {
        guard !demo, let data = try? JSONEncoder().encode(memory) else { return }
        defaults.set(data, forKey: Self.memoryKey)
    }

    /// The demo's message. `-announcementLevel warning|critical` picks
    /// another level, for screenshots of each.
    static var sample: Announcement.Message {
        let level = UserDefaults.standard.string(forKey: "announcementLevel")
            .flatMap(Announcement.Message.Level.init(rawValue:)) ?? .info
        return Announcement.Message(
            id: "demo-\(level.rawValue)", level: level, title: "Sheprd 20261209.1 is out",
            body: "Herdr 2 tabs now survive closing a workspace, and Windows updates install again.",
            link: Announcement.Message.Link(label: "Release notes", url: "https://github.com/sheprd-labs/sheprd/releases"), published: 1_796_000_000
        )
    }
}

/// Downloads the announcements and both signatures from sheprd.org, as the
/// relay list is (`PublicRelayDownload`), and has Rust check them.
enum AnnouncementDownload {
    /// Runs outside the UI actor. A missing signature counts as absent;
    /// either one can vouch for the file.
    static func fetch(memory: AnnouncementMemory, version: String) async throws -> Announcement {
        let session = PublicRelayDownload.session()
        defer { session.invalidateAndCancel() }
        async let pgp = try? PublicRelayDownload.download("announcements.json.asc", limit: 16 * 1024, session: session)
        async let ed = try? PublicRelayDownload.download("announcements.json.sig", limit: 64, session: session)
        let file = try await PublicRelayDownload.download("announcements.json", limit: 64 * 1024, session: session)
        return try await Announcement.current(
            file, openpgp: pgp, ed25519: ed, now: UInt64(max(0, Date().timeIntervalSince1970)),
            memory: memory, version: version
        )
    }
}
