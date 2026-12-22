import Foundation

/// The keyboard's floating cursor (holding the spacebar) as arrow keys, one
/// for each cell the finger travels. Only the axis that moved more steps,
/// and a step forgets the other's drift, so a sideways drag that wavers
/// never reaches Up, which would recall a shell's history.
public struct TermCursorDrag: Equatable, Sendable {
    /// The most steps one update takes, however far the finger jumped.
    public static let maxSteps = 32

    private var anchor: CGPoint?

    public init() {}

    public mutating func begin(at point: CGPoint) { anchor = point }

    public mutating func end() { anchor = nil }

    /// The arrow keys for the finger's move to `point`, over cells of
    /// `cell`; what is short of a cell counts toward the next move.
    public mutating func move(to point: CGPoint, cell: CGSize) -> [String] {
        guard point.x.isFinite, point.y.isFinite, cell.width >= 1, cell.height >= 1 else { return [] }
        guard let from = anchor else {
            anchor = point
            return []
        }
        let across = (point.x - from.x) / cell.width
        let down = (point.y - from.y) / cell.height
        let sideways = abs(across) >= abs(down)
        let travel = sideways ? across : down
        guard abs(travel) >= 1 else { return [] }
        let limit = CGFloat(Self.maxSteps)
        // Past the limit the rest of the jump is dropped, not owed.
        guard abs(travel) <= limit else {
            anchor = point
            return keys(travel, sideways: sideways, count: Self.maxSteps)
        }
        let steps = travel.rounded(.towardZero)
        anchor = sideways
            ? CGPoint(x: from.x + steps * cell.width, y: point.y)
            : CGPoint(x: point.x, y: from.y + steps * cell.height)
        return keys(travel, sideways: sideways, count: Int(abs(steps)))
    }

    private func keys(_ travel: CGFloat, sideways: Bool, count: Int) -> [String] {
        let name = sideways ? (travel > 0 ? "right" : "left") : (travel > 0 ? "down" : "up")
        return Array(repeating: name, count: count)
    }
}
