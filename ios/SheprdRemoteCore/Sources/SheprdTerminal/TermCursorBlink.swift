import Foundation

/// When the Labs renderer's cursor shows and hides, kept out of the view so
/// it is tested. The view flips it from a timer that draws one frame each
/// time, so the display link stays paused between blinks.
public struct TermCursorBlink: Equatable, Sendable {
    /// Seconds shown, then hidden, as Ghostty blinks.
    public static let interval = 0.6

    /// What the view does with its timer.
    public enum Step: Equatable, Sendable {
        case none
        /// Start it, or start its interval over.
        case start
        case stop
    }

    /// Whether the cursor shows now.
    public private(set) var shown = true
    public private(set) var running = false
    private var cursor = TermCursor()
    /// False with Reduce Motion, or away from the screen.
    private var allowed = true

    public init() {}

    /// The screen's cursor is now `cursor`: one that moved shows for a
    /// whole interval, while output elsewhere leaves the blink alone.
    public mutating func follow(_ cursor: TermCursor) -> Step {
        let moved = cursor != self.cursor
        self.cursor = cursor
        return settle(restarting: moved)
    }

    /// Blinking became welcome or not; a cursor that may not blink shows.
    public mutating func allow(_ allowed: Bool) -> Step {
        self.allowed = allowed
        return settle(restarting: false)
    }

    /// The interval passed.
    public mutating func flip() {
        guard running else { return }
        shown.toggle()
    }

    private mutating func settle(restarting: Bool) -> Step {
        // Scrolled out of view there is nothing to blink.
        let wanted = allowed && cursor.blinking && cursor.visible && cursor.row != nil
        guard wanted else {
            shown = true
            defer { running = false }
            return running ? .stop : .none
        }
        guard !running || restarting else { return .none }
        running = true
        shown = true
        return .start
    }
}
