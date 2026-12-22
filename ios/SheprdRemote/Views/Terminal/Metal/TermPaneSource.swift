import SheprdRemoteCore
import SheprdTerminal
import SwiftUI

/// Where a terminal screen's pane comes from: the computer's cell screens
/// (`TermStore`, `term_screen`), or with Settings › Labs › New terminal
/// renderer on and a computer that streams them, its raw output into the
/// phone's own emulator (`TermLiveSession`). It follows the switch, the
/// capability, and a pane that has no raw output, and never keeps both.
@MainActor
@Observable
final class TermPaneSource {
    let key: PaneKey
    @ObservationIgnored private let fleet: Fleet
    @ObservationIgnored private let look: TermLookStore
    private(set) var store: TermStore?
    private(set) var live: TermLiveSession?
    /// Following as bytes, before the first size is known to attach at.
    private(set) var awaitingSize = false
    /// The pane answered `term_unsupported`, or the emulator could not
    /// start: its screen is followed from then on.
    @ObservationIgnored private var unsupported = false
    @ObservationIgnored private var isOpen = false
    /// The room last measured, and the screen's scale.
    @ObservationIgnored private var space: CGSize = .zero
    @ObservationIgnored private var scale: CGFloat = 2

    init(key: PaneKey, fleet: Fleet, look: TermLookStore) {
        self.key = key
        self.look = look
        self.fleet = fleet
    }

    var mode: TermLiveMode {
        TermLiveMode(labs: TermRendererLab.enabled, capable: fleet.streamsTermBytes(key.device),
                     available: TermEmulator.isAvailable, unsupported: unsupported)
    }

    /// Opens the pane the way `mode` says; nothing when already open.
    func open(scale: CGFloat) {
        self.scale = scale
        guard !isOpen else { return }
        isOpen = true
        start(mode)
    }

    /// Lets go of the pane, as the screen goes away.
    func close() {
        guard isOpen else { return }
        isOpen = false
        stop()
    }

    /// Switches when the Labs switch, the capability, or the pane's answer
    /// changed the mode, letting go of the old one first.
    func refresh() {
        guard isOpen else { return }
        let wanted = mode
        let current: TermLiveMode = live != nil || awaitingSize ? .bytes : .screen
        guard wanted != current else { return }
        stop()
        start(wanted)
    }

    /// Whether the next size should be used at once: following as bytes
    /// needs one to attach at, while later ones wait for the room to settle.
    var wantsSizeNow: Bool { awaitingSize }

    /// The room the terminal has changed and settled (or is the first).
    func size(to space: CGSize) {
        self.space = space
        if awaitingSize {
            guard let size = size(look.points) else { return }
            awaitingSize = false
            attach(at: size)
        } else if let live {
            if let size = size(look.points) { live.resize(to: size) }
        } else if let store, let size = size(look.points) {
            fleet.sizeTerm(store, to: size)
        }
    }

    /// The columns and rows that fit the room at `points`, as the terminal
    /// is drawn now.
    func size(_ points: Int) -> TermSize? {
        live != nil || awaitingSize
            ? Self.liveSize(fitting: space, scale: scale, points: points, font: look.look.font)
            : look.look.size(fitting: space, points: points)
    }

    /// Whether the terminal has the width this phone asked for. One that
    /// cannot be held, or whose program refuses, keeps its own.
    var isHeld: Bool {
        if let live { return live.phase == .live && live.grid.cols == live.asked.cols }
        guard let store, let screen = store.screen, let size = store.size else { return false }
        return screen.columns == size.cols
    }

    /// The link's status changed: a dropped link shows the waiting view
    /// until the computer paints again.
    func linkChanged(_ status: LinkStatus?) {
        if case .online = status { return }
        live?.linkDropped()
    }

    /// The app came back to the foreground, which made the computer's link
    /// anew: the stopped one ended the stream, so follow on the new one.
    func linkReplaced() {
        guard let live, let link = fleet.links[key.device] else { return }
        live.relink(to: link)
    }

    /// The pane said it has no raw output.
    func liveEnded(_ phase: TermLiveSession.Phase) {
        guard phase == .unsupported else { return }
        unsupported = true
        refresh()
    }

    private func start(_ mode: TermLiveMode) {
        switch mode {
        case .screen:
            let store = fleet.openTerm(key)
            self.store = store
            TermRecorder.shared.opened(.screen, key)
            if let size = size(look.points) { fleet.sizeTerm(store, to: size) }
        case .bytes:
            if let size = Self.liveSize(fitting: space, scale: scale, points: look.points, font: look.look.font) {
                attach(at: size)
            } else {
                awaitingSize = true
            }
        }
    }

    private func attach(at size: TermSize) {
        guard let link = fleet.links[key.device], let session = TermLiveSession(key: key, link: link, size: size) else {
            unsupported = true
            start(.screen)
            return
        }
        live = session
        TermRecorder.shared.opened(.bytes, key)
    }

    private func stop() {
        awaitingSize = false
        if let live {
            live.detach()
            self.live = nil
            TermRecorder.shared.closed(.bytes, key)
        }
        if let store {
            fleet.closeTerm(store)
            self.store = nil
            TermRecorder.shared.closed(.screen, key)
        }
    }

    /// Room around the renderer's cells.
    static let inset = CGSize(width: 4, height: 2)

    /// The columns that fit `space` at `points`, and the rows that fit once
    /// those columns are fit to the width.
    static func liveSize(fitting space: CGSize, scale: CGFloat, points: Int = TermTextSize.standard, font: TermFont = TermFont()) -> TermSize? {
        let width = space.width - inset.width
        let height = space.height - inset.height
        let readable = TermCellMetrics(fontSize: CGFloat(points), scale: scale, font: font).cellSize
        guard let columns = TermSize.fitting(width: width, height: max(height, readable.height * 5), cell: readable)?.cols
        else { return nil }
        let fitted = TermCellMetrics(fontSize: TermCellMetrics.fontSize(fitting: columns, in: width, font: font), scale: scale, font: font).cellSize
        guard let rows = TermSize.fitting(width: width, height: height, cell: fitted)?.rows else { return nil }
        return TermSize(cols: columns, rows: rows)
    }
}

extension Fleet {
    /// Whether `device`'s home says it streams terminals' raw output.
    func streamsTermBytes(_ device: String) -> Bool {
        machines.first { $0.id == device }?.home?.streamsTermBytes == true
    }
}

/// Keeps a `TermPaneSource` in step with the Labs switch, the computer's
/// capability and link, and the live session's end.
struct TermPaneSourceFollowing: ViewModifier {
    @Environment(AppModel.self) private var model
    @AppStorage(TermRendererLab.key) private var labs = false
    let source: TermPaneSource?

    func body(content: Content) -> some View {
        content
            .onChange(of: labs) { source?.refresh() }
            .onChange(of: source.map { model.fleet.streamsTermBytes($0.key.device) }) { source?.refresh() }
            .onChange(of: source.flatMap { model.fleet.status(of: $0.key.device) }) { _, status in
                source?.linkChanged(status)
            }
            .onChange(of: source.flatMap { model.fleet.links[$0.key.device].map(ObjectIdentifier.init) }) { _, link in
                if link != nil { source?.linkReplaced() }
            }
            // The current view, while measurements compare it.
            .onChange(of: TermRecorder.shared.isRecording ? source?.store?.screen : nil) {
                if let source { TermScreenWatch.shared.changed(source.key) }
            }
            .onChange(of: source?.live?.phase) { _, phase in
                if let phase { source?.liveEnded(phase) }
            }
    }
}
