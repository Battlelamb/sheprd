import CoreGraphics

/// The arrow joystick key: a drag from it sends arrows for the axis it went
/// further along, faster the further it is, until the finger comes back or
/// lifts. The view asks `arrow` for what is due and sends it through the
/// terminal's own queue.
public struct TermJoystick: Equatable, Sendable {
    public typealias Instant = ContinuousClock.Instant

    public enum Direction: String, CaseIterable, Sendable {
        case up, down, left, right
        /// The key sent.
        public var key: String { rawValue }
    }

    /// The travel that starts it; closer to the key pauses it.
    public static let slop: CGFloat = 8
    /// Between arrows at no travel, how much a point takes off, and the
    /// least it gets down to, in milliseconds.
    static let slowest = 220.0, perPoint = 3.0, fastest = 40.0
    /// Repeats stop while more keys than this have not left the phone.
    public static let maxUnsent = 64

    /// The arrow being sent; nil at rest and while paused.
    public private(set) var direction: Direction?
    private var travel: CGFloat = 0
    private var last: Instant?
    /// The direction last reported by `move`, which a pause keeps.
    private var felt: Direction?

    public init() {}

    /// The finger is `translation` from where it went down. Answers whether
    /// it now points another way, which the person should feel.
    public mutating func move(to translation: CGSize) -> Bool {
        guard translation.width.isFinite, translation.height.isFinite else { return false }
        let sideways = abs(translation.width) > abs(translation.height)
        let along = sideways ? translation.width : translation.height
        travel = abs(along)
        guard travel >= Self.slop else {
            direction = nil
            return false
        }
        let now: Direction = sideways ? (along > 0 ? .right : .left) : (along > 0 ? .down : .up)
        if now != direction { turned = true }
        direction = now
        defer { felt = now }
        return now != felt
    }

    /// The finger lifted, the touch was cancelled, or the terminal was left.
    public mutating func end() { self = TermJoystick() }

    /// Between two arrows at the finger's travel.
    public var interval: Duration {
        .milliseconds(max(Self.fastest, Self.slowest - Self.perPoint * Double(travel)))
    }

    /// Set until the first arrow of a new direction, which comes at once.
    private var turned = false

    /// When the next arrow is due; nil at rest.
    public func due(at now: Instant) -> Instant? {
        guard direction != nil else { return nil }
        guard let last else { return now }
        // A finger wavering between two directions still sends no faster
        // than the fastest repeat.
        return last.advanced(by: turned ? .milliseconds(Self.fastest) : interval)
    }

    /// The arrow to send now, if one is due and `unsent` keys leave room.
    public mutating func arrow(at now: Instant, unsent: Int) -> Direction? {
        guard let direction, let due = due(at: now), due <= now, unsent <= Self.maxUnsent else { return nil }
        last = now
        turned = false
        return direction
    }
}
