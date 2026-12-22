import SheprdRemoteCore
import SheprdTerminal
import SwiftUI
import Synchronization

/// Sends what is typed into one terminal, in order: one request at a
/// time, with keys typed meanwhile gathered into the next, so fast
/// typing neither reorders nor floods the computer. While the computer is
/// out of reach, `TermSendQueue` says what waits, for how long, and what
/// only the person may send. None of it is ever saved or logged.
@MainActor
@Observable
final class TermTyping {
    let key: PaneKey
    /// Held or locked by the key row.
    var latch = TermModifierLatch()
    private(set) var problem: String?
    /// What was typed but is not on the screen yet.
    var echo: TermEcho { queue.echo }
    var phase: TermSendQueue.Phase { queue.phase }
    /// Whether something typed cannot leave now.
    var waits: Bool { queue.phase != .ready && !queue.isEmpty }
    /// Keys that have not left the phone.
    var pendingKeys: Int { queue.pendingKeys }
    /// What an input method is composing, typed once a candidate is picked.
    var composing = ""
    private var queue = TermSendQueue()
    @ObservationIgnored private var callbacks: [Int: (Bool) -> Void] = [:]
    @ObservationIgnored private var nextTag = 0
    @ObservationIgnored private var draining = false
    /// The terminal's screen went away: nothing may wait any more.
    @ObservationIgnored private var left = false
    /// The connection the screen went away on.
    @ObservationIgnored private var leftOn: UUID?
    /// Checks each second while input waits, for its age and the link.
    @ObservationIgnored private var watch: Task<Void, Never>?
    @ObservationIgnored private weak var fleet: Fleet?

    init(key: PaneKey, fleet: Fleet) {
        self.key = key
        self.fleet = fleet
    }

    /// Typed text, with the held modifiers, which are then released unless
    /// locked. The keyboard has already applied its own shift.
    func type(_ text: String) {
        enqueue(latch.sends(for: text))
        latch.keyPressed()
    }

    /// A named key (`esc`, `up`) or a combination (`ctrl+c`), with the held
    /// modifiers added.
    func press(_ name: String) {
        enqueue([.keys([TermInput.pressed(name, held: latch.active)])])
        latch.keyPressed()
    }

    /// Arrow keys from a cursor drag, with a latched shift or a lock. A drag outruns
    /// a slow link, so what does not fit in one request is dropped; answers
    /// whether any was taken.
    func drag(_ names: [String]) -> Bool {
        let room = TermInput.maxKeys - queue.pendingKeys
        guard room > 0, !names.isEmpty else { return false }
        return enqueue([.keys(names.prefix(room).map { TermInput.pressed($0, held: latch.afterKey) })])
    }

    /// Pastes `text` whole, over as many requests as it takes; text past
    /// what one paste may send is refused rather than cut off. `done` hears
    /// whether all of it reached the terminal, so a caller can keep what
    /// failed to arrive.
    func paste(_ text: String, done: ((Bool) -> Void)? = nil) {
        guard !text.isEmpty else { return }
        guard text.utf8.count <= TermInput.maxPasted else {
            problem = "That text is too long to paste; the limit is 1 MB."
            done?(false)
            return
        }
        enqueue(TermInput.pastes(for: text), done: done)
    }

    /// `done` is called once, after the last of `sends` is delivered or
    /// dropped.
    @discardableResult
    private func enqueue(_ sends: [TermInput.Send], done: ((Bool) -> Void)? = nil) -> Bool {
        guard !sends.isEmpty else { return false }
        follow()
        var tag: Int?
        if let done {
            nextTag += 1
            tag = nextTag
            callbacks[nextTag] = done
        }
        // Now, not once a request failed: by then the home may already
        // show what took the program's place.
        guard queue.enqueue(sends, at: .now, tag: tag, program: machine.map(current)) else {
            problem = "That is more than can wait to be sent, so it was not added."
            finish([tag].compactMap { $0 }, false)
            return false
        }
        // Not a key that waits for the link: that is no measure of typing.
        if queue.phase == .ready { TermRecorder.shared.pressed(in: key) }
        if queue.isEmpty {
            if queue.echo.allTaken { scheduleSettle() }
            return true
        }
        proceed()
        return true
    }

    // MARK: Waiting

    /// The screen shows again.
    func enter() { left = false }

    /// The screen went away: what waits is dropped, and a lock ends. Keys typed
    /// just before still follow a request that is out, but only over this connection.
    func leave() {
        left = true
        leftOn = machine?.connectionID
        latch.leave()
        if queue.phase != .ready { discard() }
    }

    /// The person sends what was held.
    func send() {
        follow()
        queue.release(at: .now)
        problem = nil
        proceed()
    }

    /// Drops everything that has not left.
    func discard() {
        problem = nil
        finish(queue.failAll(), false)
    }

    /// The computer stopped the terminal.
    func ended() {
        guard waits else { return }
        discard()
        problem = Self.endedText
    }

    /// The link, the home, or the lock changed, or a second passed.
    func check() {
        follow()
        proceed()
    }

    private static let endedText = "The program this was typed for has ended, so it was not sent."

    /// Brings the queue in step with the lock, the link, and the pane.
    private func follow() {
        guard fleet != nil else { return }
        if LockState.shared.hidesNames, queue.phase != .ready || !queue.isEmpty { return discard() }
        let machine = machine
        if left, !queue.isEmpty, machine?.connectionID != leftOn || !(machine.map { Fleet.isOnline($0.status) } ?? false) {
            return discard()
        }
        switch machine?.status {
        case nil, .revoked?:
            // Nothing to wait for: the next call says why.
            if waits { discard() }
            if !queue.linked { queue.link(up: true, at: .now) }
        case .online?:
            // The home is the first to say what became of the pane, so
            // nothing that waited leaves before it came.
            guard queue.phase != .ready, let machine, machine.watching else { return }
            if queue.outlived(by: current(machine)) { return ended() }
            if !queue.linked { queue.link(up: true, at: .now) }
        case .connecting?, .offline?, .relayBanned?, .outdated?:
            if queue.linked {
                queue.link(up: false, at: .now)
            }
            if queue.isOverdue(at: .now) { queue.expire(at: .now) }
        }
    }

    private var machine: Fleet.Machine? { fleet?.machines.first { $0.id == key.device } }

    private func current(_ machine: Fleet.Machine) -> TermProgram {
        TermProgram(pane: key.pane, in: machine.home?.workspaces.flatMap(\.terminals) ?? [])
    }

    /// Sends what may leave, and watches over what may not.
    private func proceed() {
        guard !queue.isEmpty else { return }
        if queue.phase == .ready {
            guard !draining else { return }
            draining = true
            Task { await drain() }
        } else if watch == nil {
            watch = Task { [weak self] in
                while !Task.isCancelled {
                    try? await Task.sleep(for: .seconds(1))
                    guard let self, self.waits else { break }
                    self.check()
                }
                self?.watch = nil
            }
        }
    }

    // MARK: Sending

    private func drain() async {
        defer { draining = false }
        while let fleet {
            // Locked or offline since the last request: nothing more leaves.
            follow()
            guard let batch = queue.popNext(at: .now) else { break }
            let send = batch.send
            let pane = key.pane
            let began = Began()
            do {
                try await fleet.call(key.device) { client, token in
                    began.mark()
                    switch send {
                    case let .keys(keys): try await client.termKeys(keys, pane: pane, bearer: token)
                    case let .paste(text): try await client.termPaste(text, pane: pane, bearer: token)
                    }
                }
                problem = nil
                queue.delivered(at: .now)
                finish([batch.tag].compactMap { $0 }, true)
                scheduleSettle()
            } catch {
                failed(batch, error, began: began.value)
                // The link's status can lag behind the failure and still
                // say online: the watch tries again in a second, rather
                // than this loop at once.
                if queue.phase != .ready { break }
            }
        }
        proceedAfterDrain()
    }

    /// Input that came to wait while a request was out needs its watch.
    private func proceedAfterDrain() {
        if queue.phase != .ready { proceed() }
    }

    private func failed(_ batch: TermSendQueue.Batch, _ error: any Error, began: Bool) {
        switch TermSendFailure(error, began: began, refused: refused(error)) {
        case .unsent where !left:
            queue.unsent()
        case .unsure where !left:
            // Never sent again: it may have arrived. What follows it waits
            // for the person, who can see what the terminal made of it.
            problem = error.localizedDescription
            finish(queue.lost(), false)
            if queue.isEmpty { scheduleSettle() }
        case .unsent, .refused, .unsure:
            // What failed is dropped rather than replayed later into
            // a screen that has moved on.
            problem = error.localizedDescription
            finish([batch.tag].compactMap { $0 } + queue.failAll(), false)
        }
    }

    /// Whether something said no, rather than nothing having answered.
    private func refused(_ error: any Error) -> Bool {
        switch error {
        case let RemoteError.status(status, _): return TermSendFailure.refuses(status: status)
        case FleetError.demo, LinkError.unauthorized: return true
        default: break
        }
        switch fleet?.status(of: key.device) {
        case nil, .revoked?: return true
        default: return false
        }
    }

    private func finish(_ tags: [Int], _ delivered: Bool) {
        for tag in tags { callbacks.removeValue(forKey: tag)?(delivered) }
    }

    private func scheduleSettle() {
        Task { [weak self] in
            // Typing since pushes this back: a later delivery
            // tries again after its own wait.
            try? await Task.sleep(for: TermEcho.quiet)
            self?.queue.settle(at: .now)
        }
    }
}

/// Whether a request was handed to the network, set from off the main actor.
private final class Began: Sendable {
    private let state = Mutex(false)
    var value: Bool { state.withLock { $0 } }
    func mark() { state.withLock { $0 = true } }
}

/// Offers to send or discard what was typed and no longer leaves by itself.
struct TermHeldBanner: View {
    let typing: TermTyping
    let hold: TermSendQueue.Hold
    let online: Bool

    var body: some View {
        BannerCard(
            symbol: "clock.badge.exclamationmark",
            tint: .orange,
            title: "Not sent yet",
            message: message,
            primary: online ? SurfaceAction(label: "Send") { typing.send() } : nil,
            secondary: SurfaceAction(label: "Discard") { typing.discard() }
        )
        .padding(8)
        .background(.bar)
    }

    private var message: String {
        let why = switch hold {
        case .stale: "You typed this more than 30 seconds ago, while the computer was out of reach."
        case .unsure: "The keys before this may or may not have reached the computer."
        }
        return online ? why : why + " You can send it once the computer is connected."
    }
}

/// Keeps a terminal's waiting input in step with its computer's link and
/// home, the app lock, and the terminal's end.
struct TermTypingFollowing: ViewModifier {
    @Environment(AppModel.self) private var model
    let typing: TermTyping?
    /// The computer stopped sending the terminal.
    let ended: Bool

    func body(content: Content) -> some View {
        let machine = typing.flatMap { typing in model.fleet.machines.first { $0.id == typing.key.device } }
        content
            .onChange(of: machine?.status) { typing?.check() }
            .onChange(of: machine?.watching) { typing?.check() }
            .onChange(of: LockState.shared.hidesNames) { typing?.check() }
            .onChange(of: ended) { _, ended in if ended { typing?.ended() } }
    }
}
