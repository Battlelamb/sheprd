import Foundation

/// A color the emulator resolved, palette entries included.
public struct TermRGB: Hashable, Sendable {
    public var r: UInt8, g: UInt8, b: UInt8

    public init(_ r: UInt8, _ g: UInt8, _ b: UInt8) {
        self.r = r
        self.g = g
        self.b = b
    }
}

/// How many columns a cell's character covers.
public enum TermCellWidth: UInt8, Sendable {
    case narrow
    /// The first of a wide character's two cells; it holds the character.
    case wide
    /// The second cell of a wide character; draw nothing there.
    case spacerTail
    /// The last cell of a row whose wide character wrapped to the next one.
    case spacerHead
}

/// SGR 4's underline styles.
public enum TermUnderline: UInt8, Sendable {
    case none, single, double, curly, dotted, dashed
}

/// A cell's text attributes other than its colors.
public struct TermCellStyle: OptionSet, Hashable, Sendable {
    public let rawValue: UInt8
    public init(rawValue: UInt8) { self.rawValue = rawValue }

    public static let bold = Self(rawValue: 1 << 0)
    public static let italic = Self(rawValue: 1 << 1)
    public static let faint = Self(rawValue: 1 << 2)
    public static let inverse = Self(rawValue: 1 << 3)
    public static let invisible = Self(rawValue: 1 << 4)
    public static let strikethrough = Self(rawValue: 1 << 5)
    public static let overline = Self(rawValue: 1 << 6)
    public static let blink = Self(rawValue: 1 << 7)
}

/// One cell of the emulator's screen, colors already resolved.
public struct TermGridCell: Equatable, Sendable {
    /// The character's first scalar; 0 for an empty cell.
    public var scalar: UInt32 = 0
    /// Any scalars after the first: combining marks, emoji modifiers and
    /// joiners. Empty, and so not allocated, for nearly every cell.
    public var extra: [UInt32] = []
    /// Its own foreground; nil for the terminal's default.
    public var foreground: TermRGB?
    /// Its own background; nil for the terminal's default.
    public var background: TermRGB?
    /// The underline's own color; nil to use the foreground.
    public var underlineColor: TermRGB?
    public var style: TermCellStyle = []
    public var underline: TermUnderline = .none
    public var width: TermCellWidth = .narrow

    public init() {}

    /// Whether the cell shows a character.
    public var hasText: Bool { scalar != 0 }

    /// The cell's character as text, for tests and accessibility.
    public var text: String {
        guard scalar != 0 else { return "" }
        var string = String.UnicodeScalarView()
        for value in [scalar] + extra {
            if let scalar = Unicode.Scalar(value) { string.append(scalar) }
        }
        return String(string)
    }
}

/// A row of cells and the columns of it the selection covers.
public struct TermGridRow: Equatable, Sendable {
    public var cells: [TermGridCell]
    /// Selected columns, inclusive.
    public var selected: ClosedRange<Int>?

    public init(cells: [TermGridCell], selected: ClosedRange<Int>? = nil) {
        self.cells = cells
        self.selected = selected
    }

    /// The row's text, wide characters once, trailing blanks kept.
    public var text: String {
        cells.reduce(into: "") { text, cell in
            switch cell.width {
            case .spacerTail, .spacerHead: break
            case .narrow, .wide: text += cell.hasText ? cell.text : " "
            }
        }
    }
}

/// Where and how the cursor shows.
public struct TermCursor: Equatable, Sendable {
    public enum Shape: Sendable { case block, bar, underline, hollowBlock }
    /// Its cell in the viewport, nil when scrolled out of view.
    public var row: Int?
    public var column: Int?
    /// Whether the program shows it (DECTCEM).
    public var visible: Bool
    public var blinking: Bool
    public var shape: Shape
    /// On the right half of a wide character.
    public var wideTail: Bool
    /// The color the program set for it, if any.
    public var color: TermRGB?

    public init(row: Int? = nil, column: Int? = nil, visible: Bool = true, blinking: Bool = false,
                shape: Shape = .block, wideTail: Bool = false, color: TermRGB? = nil) {
        self.row = row
        self.column = column
        self.visible = visible
        self.blinking = blinking
        self.shape = shape
        self.wideTail = wideTail
        self.color = color
    }
}

/// The scrollable area, in rows: the history plus the screen.
public struct TermScrollbar: Equatable, Sendable {
    /// Rows in all, history included.
    public var total: Int
    /// The viewport's first row, counted from the top of the history.
    public var offset: Int
    /// Rows the viewport shows.
    public var visible: Int

    public init(total: Int, offset: Int, visible: Int) {
        self.total = total
        self.offset = offset
        self.visible = visible
    }

    /// Whether the viewport shows the newest rows, so output follows.
    public var atBottom: Bool { offset + visible >= total }
}

/// What changed since the last frame the renderer took.
public struct TermFrame: Sendable {
    /// Every row changed: redraw them all.
    public var full: Bool
    public var columns: Int
    public var rows: Int
    /// The rows that changed, by viewport row. With `full`, every row.
    public var changed: [Int: TermGridRow]
    public var cursor: TermCursor
    public var foreground: TermRGB
    public var background: TermRGB
    public var scrollbar: TermScrollbar

    public init(full: Bool, columns: Int, rows: Int, changed: [Int: TermGridRow], cursor: TermCursor,
                foreground: TermRGB, background: TermRGB, scrollbar: TermScrollbar) {
        self.full = full
        self.columns = columns
        self.rows = rows
        self.changed = changed
        self.cursor = cursor
        self.foreground = foreground
        self.background = background
        self.scrollbar = scrollbar
    }
}

/// A cell in the whole scrollable area: `row` counts from the top of the
/// history, as `TermScrollbar.offset` does, so it stays put while the
/// viewport scrolls.
public struct TermScreenPoint: Hashable, Comparable, Sendable {
    public var row: Int
    public var column: Int

    public init(row: Int, column: Int) {
        self.row = row
        self.column = column
    }

    public static func < (lhs: Self, rhs: Self) -> Bool {
        (lhs.row, lhs.column) < (rhs.row, rhs.column)
    }
}

/// A selection in the whole scrollable area, both ends inclusive.
public struct TermScreenSelection: Hashable, Sendable {
    public var start: TermScreenPoint
    public var end: TermScreenPoint

    public init(start: TermScreenPoint, end: TermScreenPoint) {
        self.start = min(start, end)
        self.end = max(start, end)
    }
}
