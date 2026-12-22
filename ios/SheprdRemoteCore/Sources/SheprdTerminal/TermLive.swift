import Foundation
import SheprdRemoteCore

/// Which view a terminal screen uses: the Labs renderer fed the pane's
/// raw output (`term_attach`), or the computer's cell screens
/// (`term_screen`), as before (docs/ios-terminal-ghostty-spike.md).
public enum TermLiveMode: Equatable, Sendable {
    case bytes
    case screen

    /// Bytes only with the Labs switch on, a computer whose home says it
    /// streams them, libghostty-vt in this build, a pane that has not
    /// answered `term_unsupported` (Herdr 1 on an older Mac, tmux, Sheprd),
    /// and VoiceOver off: the Metal renderer has no text VoiceOver can
    /// read, while the screen view reads each row.
    public init(labs: Bool, capable: Bool, available: Bool, unsupported: Bool, voiceOver: Bool = false) {
        self = labs && capable && available && !unsupported && !voiceOver ? .bytes : .screen
    }
}

/// What the phone does with one event of a terminal followed as bytes.
public enum TermLiveStep: Equatable, Sendable {
    /// Apply `event` to the emulator, first taking `size` when the paint
    /// carries one, then acknowledge everything through `seq`.
    case apply(TermStreamEvent, seq: UInt64, size: TermSize?)
    /// The pane has no raw output: follow its screen instead.
    case unsupported
    /// The computer stopped; nil when the stream just closed.
    case ended(String?)

    /// The largest size a paint may set: wider than any desktop pane
    /// (a 5K display in a small font), yet half a million cells at most.
    public static let largestPaint = TermSize(cols: 1000, rows: 500)

    public init(_ event: TermPaneEvent) {
        switch event {
        case let .bytes(bytes):
            guard bytes.reset else {
                self = .apply(.bytes(bytes.data), seq: bytes.seq, size: nil)
                return
            }
            // A paint is for the size it says, which is the phone's own
            // until a resize lands or while the desktop holds another. The
            // computer's word is capped, so no size it sends can make the
            // emulator allocate more than `largestPaint` holds.
            let size = bytes.columns.flatMap { columns in
                bytes.rows.map { TermSize(cols: columns, rows: $0) }
            }.flatMap { $0.cols > 0 && $0.rows > 0 ? $0 : nil }.map {
                TermSize(cols: min($0.cols, Self.largestPaint.cols), rows: min($0.rows, Self.largestPaint.rows))
            }
            self = .apply(.reset(bytes.data), seq: bytes.seq, size: size)
        case .unsupported:
            self = .unsupported
        case let .ended(reason):
            self = .ended(reason)
        }
    }
}

/// Paces `term_ack`: the computer stops sending once 256 KiB go
/// unacknowledged and only paints afresh after the phone acknowledged all
/// it sent, so every byte applied is acknowledged soon, but not one
/// message per small chunk. A paint is acknowledged at once.
public struct TermAckPacer: Equatable, Sendable {
    /// An eighth of the computer's window: a busy terminal never waits on
    /// acknowledgements, a quiet one sends few.
    public static let threshold: UInt64 = 32 * 1024

    public private(set) var applied: UInt64 = 0
    public private(set) var acked: UInt64 = 0

    public init() {}

    /// Bytes through `seq` were applied: the `seq` to acknowledge now, or
    /// nil to wait for `flush` once the stream goes quiet.
    public mutating func applied(through seq: UInt64, reset: Bool) -> UInt64? {
        // A paint whose count went back is a new attach (after a
        // reconnect), whose count starts again at zero.
        if reset && seq < applied {
            acked = 0
        }
        applied = seq
        guard reset || applied &- acked >= Self.threshold else { return nil }
        acked = applied
        return applied
    }

    /// The stream went quiet: whatever is left to acknowledge.
    public mutating func flush() -> UInt64? {
        guard applied != acked else { return nil }
        acked = applied
        return applied
    }
}

/// How a terminal followed as bytes ended.
public enum TermLiveOutcome: Equatable, Sendable {
    /// `term_unsupported`: follow its screen instead.
    case unsupported
    /// The computer stopped it, saying why, or the stream closed (nil).
    case ended(String?)
    /// The phone let go of it (`Task` cancelled).
    case cancelled
}

/// Feeds one pane's byte stream to the emulator off the main thread and
/// acknowledges what was applied (`TermAckPacer`), until the stream ends.
public actor TermLiveFeed {
    private let apply: @Sendable (TermStreamEvent, TermSize?) -> Void
    private let ack: @Sendable (UInt64) async -> Void
    private let quiet: Duration
    private var pacer = TermAckPacer()
    private var flushing: Task<Void, Never>?

    /// `apply` takes each event and, on a paint, the size it is for;
    /// `ack` sends `term_ack`; `quiet` is how long the stream must be still
    /// before the rest is acknowledged.
    public init(apply: @escaping @Sendable (TermStreamEvent, TermSize?) -> Void,
                ack: @escaping @Sendable (UInt64) async -> Void,
                quiet: Duration = .milliseconds(30)) {
        self.apply = apply
        self.ack = ack
        self.quiet = quiet
    }

    public func run(_ events: AsyncStream<TermPaneEvent>) async -> TermLiveOutcome {
        defer { flushing?.cancel() }
        for await event in events {
            if Task.isCancelled { return .cancelled }
            switch TermLiveStep(event) {
            case let .apply(event, seq, size):
                apply(event, size)
                let reset = if case .reset = event { true } else { false }
                if let seq = pacer.applied(through: seq, reset: reset) {
                    flushing?.cancel()
                    flushing = nil
                    await ack(seq)
                } else {
                    scheduleFlush()
                }
            case .unsupported:
                return .unsupported
            case let .ended(reason):
                return .ended(reason)
            }
        }
        return Task.isCancelled ? .cancelled : .ended(nil)
    }

    private func scheduleFlush() {
        guard flushing == nil else { return }
        let quiet = quiet
        flushing = Task { [weak self] in
            try? await Task.sleep(for: quiet)
            guard !Task.isCancelled else { return }
            await self?.flush()
        }
    }

    private func flush() async {
        flushing = nil
        if let seq = pacer.flush() { await ack(seq) }
    }
}

/// Where a swipe on the terminal goes (the plan's "Scrolling" rule): never
/// both places.
public enum TermScrollRoute: Equatable, Sendable {
    /// The phone's own scrollback; nothing goes to the computer.
    case local
    /// `term_scroll` wheel notches, for a program on the alternate screen
    /// or one that asked for mouse reports; the local view stays.
    case remote

    public init(alternateScreen: Bool, mouseTracking: Bool) {
        self = alternateScreen || mouseTracking ? .remote : .local
    }
}

/// Turns a swipe into wheel notches as the current view does: one notch
/// per line of finger travel, then a coast as far as iOS predicts.
public struct TermWheelSwipe: Equatable, Sendable {
    /// Lines one notch moves on the computer.
    public static let notchLines = 3
    /// The most notches one fling coasts.
    public static let coastLimit = 40

    private var sent = 0

    public init() {}

    /// The finger moved to `translation` points (down going back into the
    /// history): the notches to send now, above zero going back.
    public mutating func moved(to translation: CGFloat, line: CGFloat) -> Int {
        guard line > 0 else { return 0 }
        let target = Int((translation / line).rounded(.towardZero))
        defer { sent = target }
        return target - sent
    }

    /// The finger let go at `translation`, heading for `predicted`: the
    /// notches to coast, sent one by one.
    public mutating func ended(at translation: CGFloat, predicted: CGFloat, line: CGFloat) -> Int {
        sent = 0
        guard line > 0 else { return 0 }
        let rest = Int(((predicted - translation) / line).rounded(.towardZero))
        return max(-Self.coastLimit, min(Self.coastLimit, rest))
    }
}

extension TermSize {
    /// The columns and rows `width` by `height` points hold in cells of
    /// `cell` points, or nil when that is too small to be a terminal.
    public static func fitting(width: CGFloat, height: CGFloat, cell: CGSize) -> TermSize? {
        guard cell.width > 0, cell.height > 0, width.isFinite, height.isFinite else { return nil }
        // Clamped before converting, so no room is too large to count.
        let cols = Int(min(400, max(0, (width / cell.width).rounded(.down))))
        let rows = Int(min(200, max(0, (height / cell.height).rounded(.down))))
        guard cols >= 20, rows >= 5 else { return nil }
        return TermSize(cols: cols, rows: rows)
    }
}
