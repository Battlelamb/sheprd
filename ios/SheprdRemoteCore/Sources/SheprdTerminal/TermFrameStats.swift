import Foundation

/// Frame timing for the Labs renderer, which the spike's measurements read
/// (docs/ios-terminal-ghostty-spike.md, Measurements): how long each frame
/// took to build and encode, and how many display refreshes were missed.
public struct TermFrameStats: Equatable, Sendable {
    /// A summary over the frames since the last `summary()`.
    public struct Summary: Equatable, Sendable {
        /// Frames drawn.
        public var frames: Int
        /// Frames drawn per second of wall time.
        public var fps: Double
        /// CPU time to build and encode a frame, in milliseconds.
        public var p50: Double
        public var p95: Double
        public var worst: Double
        /// Display refreshes missed while drawing.
        public var late: Int
        /// The display's refresh interval, in milliseconds.
        public var refresh: Double
    }

    private var work: [Double] = []
    private var late = 0
    private var started: Double?
    private var last: Double?
    private var refresh = 0.0

    public init() {}

    /// Records a display link tick, drawn or not: one coming more than a
    /// refresh and a half after the last missed every refresh in between,
    /// as when the main thread was busy. Frames follow the output, so gaps
    /// between drawn frames alone say nothing.
    /// Returns how many it missed.
    @discardableResult
    public mutating func tick(at time: Double, interval: Double) -> Int {
        if started == nil { started = time }
        var missed = 0
        if let last, interval > 0, time - last > interval * 1.5 {
            missed = max(1, Int(((time - last) / interval).rounded()) - 1)
        }
        late += missed
        last = time
        refresh = interval * 1000
        return missed
    }

    /// Records a drawn frame and the CPU milliseconds it took.
    public mutating func record(at time: Double, work milliseconds: Double) {
        if started == nil { started = time }
        work.append(milliseconds)
    }

    /// Forgets the last tick, as after an idle pause, so a display link
    /// resuming does not count as a missed refresh.
    public mutating func resumed() {
        last = nil
    }

    /// The frames since the last summary, nil when none were drawn; starts
    /// a new window.
    public mutating func summary(at time: Double) -> Summary? {
        defer {
            work.removeAll(keepingCapacity: true)
            late = 0
            started = nil
        }
        guard !work.isEmpty, let started else { return nil }
        let sorted = work.sorted()
        func percentile(_ fraction: Double) -> Double {
            sorted[min(sorted.count - 1, Int((Double(sorted.count - 1) * fraction).rounded()))]
        }
        let seconds = max(time - started, 0.001)
        return Summary(frames: sorted.count, fps: Double(sorted.count) / seconds, p50: percentile(0.5),
                       p95: percentile(0.95), worst: sorted.last ?? 0, late: late, refresh: refresh)
    }
}
