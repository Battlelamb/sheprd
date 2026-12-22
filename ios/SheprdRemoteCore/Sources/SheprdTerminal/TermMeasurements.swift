import Foundation

/// A distribution of durations in fixed memory, however long a run is:
/// tenths of a millisecond, exact for the largest.
public struct TermHistogram: Equatable, Sendable {
    /// Milliseconds a bucket covers, and the first that shares the last one.
    static let bucket = 0.1
    static let limit = 1000.0

    private var buckets: [Int: Int] = [:]
    public private(set) var count = 0
    public private(set) var worst = 0.0

    public init() {}

    public mutating func record(_ milliseconds: Double) {
        guard milliseconds.isFinite, milliseconds >= 0 else { return }
        buckets[Int((min(milliseconds, Self.limit) / Self.bucket).rounded()), default: 0] += 1
        count += 1
        worst = max(worst, milliseconds)
    }

    /// The duration `fraction` of the samples stay within; nil without any.
    public func percentile(_ fraction: Double) -> Double? {
        guard count > 0 else { return nil }
        let rank = max(1, Int((Double(count) * min(1, max(0, fraction))).rounded(.up)))
        var seen = 0
        for (bucket, samples) in buckets.sorted(by: { $0.key < $1.key }) {
            seen += samples
            if seen >= rank { return min(Double(bucket) * Self.bucket, worst) }
        }
        return worst
    }
}

/// What the spike's measurements need (docs/ios-terminal-ghostty-spike.md,
/// Measurements), gathered while the Labs recorder is on, once for each way
/// a terminal reaches the phone. It holds counts and times only: never a
/// terminal's contents, what was typed, or which terminal or computer.
public struct TermMeasurements: Sendable {
    /// How a terminal is followed, named for its live message.
    public enum Path: String, CaseIterable, Sendable {
        case bytes = "term_bytes"
        case screen = "term_screen"
        /// Recorded output in the Renderer Demo, which no computer sends.
        case demo

        var title: String {
            switch self {
            case .bytes: "New renderer (term_bytes)"
            case .screen: "Current view (term_screen)"
            case .demo: "Renderer Demo (recorded output)"
            }
        }
    }

    /// A key that shows nothing within this long had no echo to time.
    public static let echoLimit = 2.0

    struct Run: Equatable, Sendable {
        /// Time between frames shown on refreshes in a row, and the CPU
        /// time each took.
        var frames = TermHistogram()
        var work = TermHistogram()
        var refreshes = 0
        var missed = 0
        /// The shortest refresh seen, in milliseconds: the display's rate.
        var refresh: Double?
        var echoes = TermHistogram()
        var silent = 0
        var received = 0
        var messages = 0
        /// Seconds any terminal was open, and how many are.
        var open = 0.0
        var opened = 0
        var openedAt: Double?
        var mostOpen = 0

        func seconds(at time: Double) -> Double { open + (openedAt.map { max(0, time - $0) } ?? 0) }
    }

    private(set) var runs: [Path: Run] = [:]
    /// The key being timed in each terminal: when it was pressed, and how
    /// the terminal was followed then.
    private var keys: [String: (path: Path, pressed: Double)] = [:]
    public private(set) var started: Double
    private var footprint: (start: Int, last: Int, most: Int)?
    /// What the memory test measured: panes open at once, and bytes each.
    private var panes: [(count: Int, each: Int)] = []

    public init(started: Double, open: [Path: Int] = [:]) {
        self.started = started
        for (path, count) in open where count > 0 {
            runs[path] = Run(opened: count, openedAt: started, mostOpen: count)
        }
    }

    private mutating func run(_ path: Path, _ change: (inout Run) -> Void) {
        change(&runs[path, default: Run()])
    }

    // MARK: Recording

    public mutating func opened(_ path: Path, at time: Double) {
        run(path) {
            if $0.opened == 0 { $0.openedAt = time }
            $0.opened += 1
            $0.mostOpen = max($0.mostOpen, $0.opened)
        }
    }

    public mutating func closed(_ path: Path, at time: Double) {
        run(path) {
            guard $0.opened > 0 else { return }
            $0.opened -= 1
            guard $0.opened == 0 else { return }
            $0.open = $0.seconds(at: time)
            $0.openedAt = nil
        }
    }

    /// A display refresh of `interval` seconds, `missed` ones before it.
    public mutating func refreshed(_ path: Path, interval: Double, missed: Int) {
        guard interval > 0 else { return }
        run(path) {
            $0.refreshes += 1 + missed
            $0.missed += missed
            $0.refresh = min($0.refresh ?? .infinity, interval * 1000)
        }
    }

    /// A frame took `work` CPU milliseconds.
    public mutating func drew(_ path: Path, work: Double) {
        run(path) { $0.work.record(work) }
    }

    /// Two frames, asked for on refreshes in a row, showed this many
    /// milliseconds apart.
    public mutating func showed(_ path: Path, apart milliseconds: Double) {
        run(path) { $0.frames.record(milliseconds) }
    }

    /// A message of `bytes`, as it came over the socket.
    public mutating func received(_ path: Path, bytes: Int) {
        run(path) {
            $0.received += bytes
            $0.messages += 1
        }
    }

    /// A key was pressed in `pane`. Keys pressed before the last one showed
    /// are not timed: which echo is whose cannot be told. One that showed
    /// nothing in time gives way, counted as silent.
    public mutating func pressed(_ path: Path, in pane: String, at time: Double) {
        if let key = keys[pane] {
            if time - key.pressed < Self.echoLimit { return }
            run(key.path) { $0.silent += 1 }
        }
        keys[pane] = (path, time)
    }

    /// When the key `pane` has yet to show was pressed; nil without one, or
    /// once it is too late to be an echo.
    public func waiting(in pane: String, at time: Double) -> Double? {
        keys[pane].flatMap { time - $0.pressed < Self.echoLimit ? $0.pressed : nil }
    }

    /// `pane` shows a change at `time`: when the key it echoes was pressed,
    /// nil without one, and that key is done. Whether the change is an echo
    /// cannot be told apart, so a terminal busy with other output times too
    /// short.
    public mutating func answered(_ path: Path, in pane: String, at time: Double) -> Double? {
        guard let key = keys.removeValue(forKey: pane) else { return nil }
        guard time - key.pressed < Self.echoLimit else {
            run(key.path) { $0.silent += 1 }
            return nil
        }
        return key.pressed
    }

    /// The frame with a key's echo showed this long after the key.
    public mutating func echoed(_ path: Path, after milliseconds: Double) {
        run(path) { $0.echoes.record(milliseconds) }
    }

    /// The app's memory now, in bytes.
    public mutating func memory(_ bytes: Int) {
        footprint = (footprint?.start ?? bytes, bytes, max(footprint?.most ?? bytes, bytes))
    }

    /// The memory test: `count` panes with full scrollback took `each` bytes.
    public mutating func panes(_ count: Int, each: Int) {
        panes.removeAll { $0.count == count }
        panes.append((count, each))
    }

    // MARK: Summary

    /// Everything as text to copy, `header`'s lines (app, device) first.
    public func summary(at time: Double, header: [String]) -> String {
        var lines = ["Sheprd terminal measurements"] + header + ["Recorded for \(Self.duration(time - started))"]
        for path in Path.allCases {
            // Keys still without an echo, too late for one to come.
            let expired = keys.values.count { $0.path == path && time - $0.pressed >= Self.echoLimit }
            guard var run = runs[path] ?? (expired > 0 ? Run() : nil) else { continue }
            run.silent += expired
            let seconds = run.seconds(at: time)
            lines += ["", path.title]
            lines.append("  Open: \(Self.duration(seconds)), at most \(run.mostOpen) at once")
            if let refresh = run.refresh {
                lines.append(String(format: "  Display: %.0f Hz (%.2f ms)", 1000 / refresh, refresh))
                lines.append(String(format: "  Missed refreshes: %d of %d (%.2f%%)", run.missed, run.refreshes,
                                    100 * Double(run.missed) / Double(max(1, run.refreshes))))
            }
            if run.frames.count > 0 { lines.append("  Frame to frame: \(Self.spread(run.frames))") }
            if run.work.count > 0 { lines.append("  CPU per frame: \(Self.spread(run.work))") }
            if run.echoes.count + run.silent > 0 {
                lines.append("  Key to glyph: \(Self.spread(run.echoes)); \(run.silent) without an echo")
            }
            guard path != .demo else { continue }
            let rate = seconds > 0 ? Double(run.received) / 1024 / (seconds / 60) : 0
            lines.append(String(format: "  Received: %.1f KB in %d messages, %.1f KB a minute", Double(run.received) / 1024, run.messages, rate))
        }
        if footprint != nil || !panes.isEmpty { lines += ["", "Memory"] }
        if let footprint {
            lines.append("  App: \(Self.megabytes(footprint.start)) at the start, \(Self.megabytes(footprint.last)) now, \(Self.megabytes(footprint.most)) at most")
        }
        for (count, each) in panes.sorted(by: { $0.count < $1.count }) {
            lines.append("  Test with \(count) \(count == 1 ? "pane" : "panes"): \(Self.megabytes(each)) each")
        }
        return lines.joined(separator: "\n")
    }

    private static func spread(_ histogram: TermHistogram) -> String {
        guard let p50 = histogram.percentile(0.5), let p95 = histogram.percentile(0.95), let p99 = histogram.percentile(0.99)
        else { return "none" }
        return String(format: "p50 %.1f, p95 %.1f, p99 %.1f, max %.1f ms (%d)", p50, p95, p99, histogram.worst, histogram.count)
    }

    private static func megabytes(_ bytes: Int) -> String { String(format: "%.1f MB", Double(bytes) / 1_048_576) }

    private static func duration(_ seconds: Double) -> String {
        let whole = Int(max(0, seconds).rounded())
        return whole < 60 ? "\(whole) s" : "\(whole / 60) min \(whole % 60) s"
    }
}
