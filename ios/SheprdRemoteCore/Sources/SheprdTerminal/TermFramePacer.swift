import Foundation

/// When the Labs renderer's display link pauses, and when it publishes its
/// frame timing: kept out of the view so both are tested.
///
/// The link pauses after `idleLimit` ticks without anything to draw, unless
/// the emulator still holds output (synchronized output): only a frame read
/// releases a hold past its limit, so the link keeps ticking until it does.
/// Timing goes out every `summaryEvery` seconds, and once more when the link
/// pauses, so a run that ends quickly still shows its numbers.
public struct TermFramePacer: Sendable {
    /// Half a second at 120 Hz.
    public static let idleLimit = 60
    public static let summaryEvery = 0.5

    private var stats = TermFrameStats()
    private var summarized: Double?
    private var idleTicks = 0

    public init() {}

    /// A display link tick, drawn or not; returns the refreshes missed
    /// before it.
    @discardableResult
    public mutating func tick(at time: Double, interval: Double) -> Int {
        stats.tick(at: time, interval: interval)
    }

    /// Something new to draw: count idle ticks from zero again.
    public mutating func woke() {
        idleTicks = 0
    }

    /// The link starts again after a pause: the next summary covers half a
    /// second from here, not the pause.
    public mutating func resumed() {
        idleTicks = 0
        summarized = nil
        stats.resumed()
    }

    /// A frame was drawn at `time` in `work` CPU milliseconds; returns the
    /// timing when one is due.
    public mutating func drew(at time: Double, work: Double) -> TermFrameStats.Summary? {
        idleTicks = 0
        stats.record(at: time, work: work)
        return summary(at: time, force: false)
    }

    /// A tick with nothing to draw: whether the link may pause now, and the
    /// timing when one is due or the link pauses with frames not yet shown.
    public mutating func idle(at time: Double, holding: Bool) -> (pause: Bool, summary: TermFrameStats.Summary?) {
        idleTicks += 1
        let pause = idleTicks > Self.idleLimit && !holding
        return (pause, summary(at: time, force: pause))
    }

    private mutating func summary(at time: Double, force: Bool) -> TermFrameStats.Summary? {
        let start = summarized ?? time
        if summarized == nil { summarized = time }
        guard force || time - start >= Self.summaryEvery else { return nil }
        summarized = time
        return stats.summary(at: time)
    }
}
