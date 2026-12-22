import Foundation
import os
import SheprdRemoteCore
import SheprdTerminal

private let log = Logger(subsystem: "so.pen.herdr.remote", category: "term-renderer")

/// One terminal followed as raw output (`ComputerLink.attachBytes`) into
/// the phone's own emulator, which the Labs renderer draws
/// (docs/ios-terminal-ghostty-spike.md). Parsing and acknowledging run off
/// the main thread in `TermLiveFeed`; this holds what the screen shows.
@MainActor
@Observable
final class TermLiveSession {
    enum Phase: Equatable {
        /// No paint yet, or the link dropped: the waiting view shows.
        case waiting
        case live
        /// The pane has no raw output: its screen is followed instead.
        case unsupported
        /// The computer stopped it, saying why.
        case ended
    }

    let key: PaneKey
    let emulator: TermEmulator
    private(set) var phase: Phase = .waiting
    /// The emulator's size, as the last paint set it.
    private(set) var grid: TermSize
    /// For `TermWaitingView`: why it stopped, and when it was asked.
    let store: TermStore
    /// The size last asked of the computer.
    @ObservationIgnored private(set) var asked: TermSize
    @ObservationIgnored private var link: ComputerLink
    @ObservationIgnored private var feeding: Task<Void, Never>?
    /// Which attach `feeding` runs, so an older one ending changes nothing.
    @ObservationIgnored private var attempt = 0
    /// This window's part in the pane's attach, which every window showing
    /// the pane shares (`TermByteStream`); a new one for each attach.
    @ObservationIgnored private var reader = UUID()

    /// Starts following at `size`; nil when the emulator cannot start.
    init?(key: PaneKey, link: ComputerLink, size: TermSize) {
        do {
            emulator = try TermEmulator(columns: size.cols, rows: size.rows)
        } catch {
            log.error("the emulator could not start: \(String(describing: error), privacy: .public)")
            return nil
        }
        self.key = key
        self.link = link
        grid = size
        asked = size
        store = TermStore(key: key)
        attach()
    }

    private func attach() {
        let link = link
        let emulator = emulator
        let pane = key.pane
        let size = asked
        attempt += 1
        let attempt = attempt
        let reader = UUID()
        self.reader = reader
        feeding = Task.detached(priority: .userInitiated) { [weak self] in
            let events = await link.attachBytes(pane: pane, size: size, reader: reader)
            let feed = TermLiveFeed(apply: { event, size in
                // A paint for another size renders at that size until the
                // phone's own lands.
                if let size, emulator.columns != size.cols || emulator.rows != size.rows {
                    emulator.resize(columns: size.cols, rows: size.rows)
                }
                emulator.apply(event)
                if case .reset = event {
                    Task { @MainActor in self?.painted(size, attempt: attempt) }
                }
            }, ack: { seq in
                await link.ackBytes(pane: pane, seq: seq, reader: reader)
            })
            let outcome = await feed.run(events)
            await self?.finished(outcome, attempt: attempt)
        }
    }

    private func painted(_ size: TermSize?, attempt: Int) {
        guard attempt == self.attempt, feeding != nil else { return }
        if let size, size != grid { grid = size }
        if phase != .live { phase = .live }
        store.problem = nil
    }

    private func finished(_ outcome: TermLiveOutcome, attempt: Int) {
        guard attempt == self.attempt else { return }
        feeding = nil
        switch outcome {
        case .unsupported:
            log.notice("terminal \(self.key.pane, privacy: .public) has no raw output; following its screen")
            phase = .unsupported
        case let .ended(reason):
            log.notice("terminal \(self.key.pane, privacy: .public) stopped: \(reason ?? "closed", privacy: .public)")
            store.problem = reason ?? "The computer stopped sending this terminal."
            phase = .ended
        case .cancelled:
            break
        }
    }

    /// Holds the terminal at `size`, or at what fits every window showing
    /// it; the computer paints it afresh.
    func resize(to size: TermSize) {
        guard size != asked else { return }
        asked = size
        let link = link
        let pane = key.pane
        let reader = reader
        Task { await link.resizeBytes(pane: pane, size: size, reader: reader) }
    }

    /// The link dropped: the waiting view shows until the computer paints
    /// again after `ComputerLink` attached anew.
    func linkDropped() {
        guard phase == .live else { return }
        store.askedAgain()
        phase = .waiting
    }

    /// Asks again from scratch, after the computer stopped it.
    func retry() {
        feeding?.cancel()
        store.askedAgain()
        phase = .waiting
        attach()
    }

    /// Follows on `link` instead, after the app made the computer's link
    /// anew; the screen waits for its paint.
    func relink(to link: ComputerLink) {
        guard link !== self.link else { return }
        feeding?.cancel()
        self.link = link
        store.askedAgain()
        store.problem = nil
        phase = .waiting
        attach()
    }

    /// Stops following; with the last window, the computer lets the terminal
    /// go back to its size.
    func detach() {
        attempt += 1
        feeding?.cancel()
        feeding = nil
        let link = link
        let pane = key.pane
        let reader = reader
        Task { await link.detachBytes(pane: pane, reader: reader) }
    }
}
