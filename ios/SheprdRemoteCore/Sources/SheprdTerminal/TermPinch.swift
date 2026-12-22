import CoreGraphics

/// The terminal's text size, in whole points, kept on the phone for every
/// terminal it sizes to itself.
public enum TermTextSize {
    public static let range = 6...24
    public static let standard = 12

    /// A saved size, or the default when there is none in range.
    public static func saved(_ value: Int?) -> Int {
        value.flatMap { range.contains($0) ? $0 : nil } ?? standard
    }
}

/// A pinch that resizes the terminal: the text follows the fingers, and
/// letting go leaves it at the nearest whole point.
public struct TermPinch: Equatable, Sendable {
    /// The size the pinch began at.
    public let base: Int
    /// The text's size under the fingers.
    public private(set) var live: CGFloat
    /// The whole point it would stay at now.
    public private(set) var points: Int

    public init(base: Int) {
        self.base = base
        live = CGFloat(base)
        points = base
    }

    /// The fingers are `magnification` times as far apart as at first.
    /// Answers whether that is another whole point, which the person feels.
    public mutating func pinch(_ magnification: CGFloat) -> Bool {
        guard magnification.isFinite, magnification > 0 else { return false }
        live = min(CGFloat(TermTextSize.range.upperBound), max(CGFloat(TermTextSize.range.lowerBound), CGFloat(base) * magnification))
        let now = Int(live.rounded())
        defer { points = now }
        return now != points
    }

    /// The largest size, no larger than `points`, whose text still makes a
    /// terminal, by `fits`; `points` itself when none does.
    public static func fitting(_ points: Int, _ fits: (Int) -> Bool) -> Int {
        stride(from: points, through: TermTextSize.range.lowerBound, by: -1).first(where: fits) ?? points
    }
}
