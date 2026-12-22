import CoreGraphics

/// How a selection dragged to the terminal's top or bottom edge scrolls the
/// history under the finger: slowly where the edge begins, faster toward and
/// past the end of the view.
public struct TermEdgeScroll: Equatable, Sendable {
    /// Lines a second at the edge's start and at the view's very end.
    public static let slowest: CGFloat = 4
    public static let fastest: CGFloat = 45

    /// The visible rows' height and one row's.
    public var height: CGFloat
    public var line: CGFloat

    public init(height: CGFloat, line: CGFloat) {
        self.height = height
        self.line = line
    }

    /// How tall each edge is: about a fingertip, and never so much of a
    /// short view that no room is left to select without scrolling.
    public var edge: CGFloat { max(0, min(max(line * 2, 36), height / 4)) }

    /// Points a second to scroll with the finger `y` down the visible rows:
    /// below zero back into the history, zero away from both edges.
    public func speed(at y: CGFloat) -> CGFloat {
        guard edge > 0, line > 0 else { return 0 }
        let top = edge - y
        let bottom = y - (height - edge)
        let depth = min(1, max(top, bottom) / edge)
        guard depth > 0 else { return 0 }
        let lines = Self.slowest + (Self.fastest - Self.slowest) * depth * depth
        return (top > bottom ? -lines : lines) * line
    }

    /// The offset `seconds` later, kept within the history.
    public func offset(from offset: CGFloat, at y: CGFloat, after seconds: Double, last: CGFloat) -> CGFloat {
        min(max(0, last), max(0, offset + speed(at: y) * CGFloat(max(0, min(seconds, 0.1)))))
    }
}
