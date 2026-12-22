import SheprdRemoteCore
import SheprdTerminal
import SwiftUI
import UIKit

/// Drawing the computer's cell screens (`TerminalScreen`) in the chosen
/// theme and font.
extension TermLook {
    /// Room around the rows, both sides together.
    static let inset: CGFloat = 16
    /// The largest a terminal sized to the phone is drawn.
    static let largest: CGFloat = 28

    /// The theme's default colors.
    var paper: Color { Tokens.rgb(theme.background) }
    var ink: Color { Tokens.rgb(theme.foreground) }
    /// For text the app draws on the terminal itself.
    var scheme: ColorScheme { theme.light ? .light : .dark }

    /// The color a row's last run paints, which a full-screen program
    /// fills the rest of the line with.
    func rowBackground(_ row: [TermScreen.Run]) -> Color? {
        color(TermScreen.fill(row))
    }

    /// The screen's own background: the one most rows end in, so a light
    /// themed program is not framed in dark.
    func paper(_ screen: TermScreen) -> Color {
        var counts: [String: Int] = [:]
        for row in screen.rows where !row.isEmpty {
            counts[TermScreen.fill(row) ?? "", default: 0] += 1
        }
        guard let (name, _) = counts.max(by: { $0.value < $1.value }), !name.isEmpty else { return paper }
        return color(name) ?? paper
    }

    /// The columns and rows that fit `space` at `points`.
    func size(fitting space: CGSize, points: Int) -> TermSize? {
        let width = space.width - Self.inset, height = space.height - Self.inset
        guard width > 0, height > 0 else { return nil }
        let cols = min(400, Int(width / (font.ratio.width * CGFloat(points))))
        // Rows at the size the screen is then drawn at: fit to the width,
        // so a little over `points`.
        let rows = min(200, Int(height / font.lineHeight(font.fit(columns: cols, width: width, most: Self.largest))))
        guard cols >= 20, rows >= 5 else { return nil }
        return TermSize(cols: cols, rows: rows)
    }

    /// The cells a row covers.
    static func span(_ row: [TermScreen.Run]) -> Int {
        row.reduce(0) { $0 + TermScreen.cells($1.text) }
    }

    /// A row's run backgrounds as cells the full line height, then its
    /// text, each character in its own cells.
    func cells(_ row: [TermScreen.Run], size: CGFloat, selected: ClosedRange<Int>? = nil) -> some View {
        // The theme's own selection colors, or the app's tint over the text.
        let row = selected.map { theme.selecting($0, in: row) } ?? row
        let tinted = theme.selection == nil ? selected : nil
        return Canvas { context, canvas in
            let width = font.ratio.width * size
            let face = font.font(size)
            let baseline = (canvas.height - face.lineHeight) / 2 + face.ascender
            var x: CGFloat = 0
            for run in row {
                // A Chinese, Japanese, or Korean character covers two cells.
                let span = CGFloat(TermScreen.cells(run.text)) * width
                if let fill = runBackground(run) {
                    context.fill(Path(CGRect(x: x, y: 0, width: span, height: canvas.height)), with: .color(fill))
                }
                // Hidden text (SGR 8) keeps its cells but paints nothing.
                if !run.hidden, run.text.contains(where: { Self.block($0) != nil }) {
                    let ink = foreground(run)
                    var column = 0
                    for character in run.text {
                        defer { column += TermScreen.cells(String(character)) }
                        guard let shape = Self.block(character) else { continue }
                        let cell = CGRect(x: x + CGFloat(column) * width, y: 0, width: width, height: canvas.height)
                        context.fill(Path(shape.rect(in: cell)), with: .color(ink.opacity(shape.opacity)))
                    }
                }
                if !run.hidden { glyphs(run, at: x, cell: width, size: size, baseline: baseline, in: context) }
                x += span
            }
            if let tinted {
                let cells = CGRect(x: CGFloat(tinted.lowerBound) * width, y: 0, width: CGFloat(tinted.count) * width, height: canvas.height)
                context.fill(Path(cells), with: .color(.accentColor.opacity(0.35)))
            }
        }
        // The app's own, set on its windows, would take this font's place.
        .fontDesign(nil)
    }

    /// A run's characters placed on the cell grid, as SwiftTerm,
    /// Terminal.app, and Ghostty place them: ASCII as the monospaced font
    /// sets it, and anything else (Chinese from a fallback font about 1.7
    /// cells wide, `❯`, emoji) centered in its one or two cells and shrunk
    /// if wider, so its width never moves what follows.
    private func glyphs(_ run: TermScreen.Run, at origin: CGFloat, cell: CGFloat, size: CGFloat,
                        baseline: CGFloat, in context: GraphicsContext) {
        func draw(_ text: String, column: Int, cells: Int, centered: Bool) {
            var part = run
            part.text = text
            let resolved = context.resolve(Text(styled(part, size: size)))
            let box = resolved.measure(in: CGSize(width: CGFloat.infinity, height: .infinity))
            let slot = CGFloat(cells) * cell
            let scale = centered ? min(1, slot / max(box.width, 1)) : 1
            var placed = context
            placed.translateBy(x: origin + CGFloat(column) * cell + (centered ? (slot - box.width * scale) / 2 : 0), y: baseline)
            placed.scaleBy(x: scale, y: scale)
            placed.draw(resolved, at: CGPoint(x: 0, y: -resolved.firstBaseline(in: box)), anchor: .topLeading)
        }
        var column = 0
        var ascii = ""
        var asciiColumn = 0
        for character in run.text {
            let cells = TermScreen.cells(String(character))
            if character.isASCII {
                if ascii.isEmpty { asciiColumn = column }
                ascii.append(character)
            } else {
                if !ascii.isEmpty { draw(ascii, column: asciiColumn, cells: ascii.count, centered: false) }
                ascii = ""
                // Block elements are already painted as cell shapes.
                if Self.block(character) == nil { draw(String(character), column: column, cells: cells, centered: true) }
            }
            column += cells
        }
        if !ascii.isEmpty { draw(ascii, column: asciiColumn, cells: ascii.count, centered: false) }
    }

    /// A block element or vertical line, drawn as a shape filling its cell
    /// so bars and scrollbars join; a glyph stops short of the line height.
    struct Block {
        /// The part of the cell it covers, as fractions.
        var x = 0.0, y = 0.0, width = 1.0, height = 1.0
        var opacity = 1.0

        func rect(in cell: CGRect) -> CGRect {
            CGRect(x: cell.minX + cell.width * x, y: cell.minY + cell.height * y,
                   width: cell.width * width, height: cell.height * height)
        }
    }

    static func block(_ character: Character) -> Block? {
        guard let scalar = character.unicodeScalars.first, character.unicodeScalars.count == 1 else { return nil }
        switch scalar.value {
        case 0x2588: return Block()
        case 0x2580: return Block(height: 0.5)
        case 0x2594: return Block(height: 0.125)
        case 0x2581...0x2587:
            let part = Double(scalar.value - 0x2580) / 8
            return Block(y: 1 - part, height: part)
        case 0x2589...0x258F:
            return Block(width: Double(0x2590 - scalar.value) / 8)
        case 0x2590: return Block(x: 0.5, width: 0.5)
        case 0x2595: return Block(x: 0.875, width: 0.125)
        case 0x2591: return Block(opacity: 0.25)
        case 0x2592: return Block(opacity: 0.5)
        case 0x2593: return Block(opacity: 0.75)
        // Light and heavy vertical lines, plain and dashed.
        case 0x2502, 0x2506, 0x250A, 0x254E: return Block(x: 0.45, width: 0.1)
        case 0x2503, 0x2507, 0x250B, 0x254F: return Block(x: 0.4, width: 0.2)
        default: return nil
        }
    }

    private func foreground(_ run: TermScreen.Run) -> Color {
        let shade = run.inverse ? (color(run.bg) ?? paper) : (color(run.fg) ?? ink)
        return run.dim ? shade.opacity(0.6) : shade
    }

    private func runBackground(_ run: TermScreen.Run) -> Color? {
        run.inverse ? (color(run.fg) ?? ink) : color(run.bg)
    }

    /// A run's text as shown: hidden text (SGR 8) and block elements, which
    /// are painted as cells, are blank.
    static func shown(_ run: TermScreen.Run) -> String {
        run.hidden ? String(repeating: " ", count: run.text.count) : String(run.text.map { block($0) == nil ? $0 : " " })
    }

    func styled(_ run: TermScreen.Run, size: CGFloat) -> AttributedString {
        var text = AttributedString(Self.shown(run))
        text.foregroundColor = foreground(run)
        if run.underline { text.underlineStyle = .single }
        if run.strike { text.strikethroughStyle = .single }
        text.font = Font(font.font(size, bold: run.bold, italic: run.italic))
        return text
    }

    func color(_ name: String?) -> Color? { name.flatMap(theme.color).map(Tokens.rgb) }
}
