import CoreGraphics
import SheprdRemoteCore

/// A sideways swipe from a terminal to the pane or tab beside it: when a
/// drag is one, how far the terminal follows it, and whether letting go
/// moves on. Both renderers ask here.
public struct TermPaneSwipe: Equatable, Sendable {
    public enum Step: Equatable, Sendable {
        case previous, next
    }

    /// The screen edges left to the back gesture.
    public static let edge: CGFloat = 24
    /// How far a drag moves before its direction counts.
    public static let slop: CGFloat = 10
    /// How many times further sideways than up or down it must start.
    public static let slope: CGFloat = 2
    /// The part of the width past which letting go moves on.
    public static let commit: CGFloat = 0.25
    /// The speed, in points a second, that moves on from less.
    public static let fling: CGFloat = 500

    public let step: Step
    private let width: CGFloat

    /// The swipe a drag starts, or nil when it is something else: from
    /// `start` in a window `window` wide, moved by `translation`, over a
    /// terminal `width` wide, which on an iPad is less, with these neighbors. With no terminal that way, the drag
    /// is left to whoever else wants it.
    public init?(from start: CGPoint, moved translation: CGSize, window: CGFloat, width: CGFloat, hasPrevious: Bool, hasNext: Bool) {
        guard width > 0, start.x >= Self.edge, start.x <= window - Self.edge,
              translation.width != 0, abs(translation.width) >= Self.slope * abs(translation.height)
        else { return nil }
        step = translation.width < 0 ? .next : .previous
        guard step == .next ? hasNext : hasPrevious else { return nil }
        self.width = width
    }

    /// How far to draw the terminal from its place: with the finger, but
    /// never the other way, where the swipe shows nothing.
    public func offset(_ translation: CGFloat) -> CGFloat {
        step == .next ? min(0, max(-width, translation)) : max(0, min(width, translation))
    }

    /// Whether letting go after `translation`, at `velocity` points a
    /// second, moves on rather than springs back.
    public func commits(_ translation: CGFloat, velocity: CGFloat) -> Bool {
        let sign: CGFloat = step == .next ? -1 : 1
        let along = translation * sign, speed = velocity * sign
        guard along > 0 else { return false }
        // A flick back changes one's mind, however far it went.
        if speed <= -Self.fling { return false }
        return along > width * Self.commit || speed >= Self.fling
    }
}

/// The terminals a swipe from one goes to: the other panes of its tab, then
/// the terminal tabs beside it in its workspace's list, without wrapping.
public struct TermPaneNeighbors: Equatable, Sendable {
    public struct Place: Hashable, Sendable {
        public var pane: String
        /// Its tab's name.
        public var title: String
    }

    public var previous: Place?
    public var next: Place?
    /// How many panes the terminal's tab has, and which of them it is.
    public var count = 1
    public var index = 0

    public init() {}

    /// Around `pane` among `tabs`, in list order; none when it is gone.
    public init(of pane: String, in tabs: [Home.TerminalRow]) {
        let places = tabs.flatMap { tab in tab.panes.map { Place(pane: $0.pane, title: tab.label) } }
        guard let at = places.firstIndex(where: { $0.pane == pane }) else { return }
        previous = at > 0 ? places[at - 1] : nil
        next = at + 1 < places.count ? places[at + 1] : nil
        if let tab = tabs.first(where: { $0.panes.contains { $0.pane == pane } }) {
            count = tab.panes.count
            index = tab.panes.firstIndex { $0.pane == pane } ?? 0
        }
    }

    public subscript(step: TermPaneSwipe.Step) -> Place? { step == .next ? next : previous }
}
