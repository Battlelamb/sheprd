import CoreText
import SheprdTerminal
import UIKit

/// What the atlas holds a slot for.
enum TermGlyphKey: Hashable, Sendable {
    case text(scalar: UInt32, extra: [UInt32], bold: Bool, italic: Bool, cells: UInt8)
    case shape(scalar: UInt32, cells: UInt8)
    case underline(TermUnderline)
}

/// A drawn glyph's pixels, RGBA premultiplied.
struct TermGlyphBitmap: Sendable {
    var width: Int
    var height: Int
    var pixels: Data
    /// An emoji: its own colors, not a mask to tint.
    var color: Bool
}

/// Draws glyphs with Core Text, text white so the shader tints it and emoji
/// in their own colors. Box drawing, block elements, and curly, dotted, and
/// dashed underlines are shapes filling the whole cell, as `TerminalScreen`
/// paints blocks, so they join across rows the font's glyphs would leave
/// gaps in.
///
/// Usable from any thread: it never changes once made, and Core Text's fonts
/// are safe to share. `TermGlyphAtlas` calls it off the main thread for
/// everything that may need another font.
final class TermGlyphRasterizer: @unchecked Sendable {
    let metrics: TermCellMetrics
    /// Room around each cell for glyphs that overhang it, italics mostly.
    let pad: Int
    private let regular, bold, italic, boldItalic: CTFont

    init(metrics: TermCellMetrics) {
        self.metrics = metrics
        pad = max(2, metrics.lineHeight / 4)
        let size = metrics.fontSize * metrics.scale
        regular = UIFont.monospacedSystemFont(ofSize: size, weight: .regular) as CTFont
        bold = UIFont.monospacedSystemFont(ofSize: size, weight: .bold) as CTFont
        italic = CTFontCreateCopyWithSymbolicTraits(regular, 0, nil, .traitItalic, .traitItalic) ?? regular
        boldItalic = CTFontCreateCopyWithSymbolicTraits(bold, 0, nil, .traitItalic, .traitItalic) ?? bold
    }

    /// Loads the fonts Core Text falls back to for CJK, symbols, and emoji,
    /// whose first use costs tens of milliseconds, before output needs them.
    func warm() {
        for scalar: UInt32 in [0x4E2D, 0x3042, 0xD55C, 0x276F, 0x1F680] {
            _ = draw(.text(scalar: scalar, extra: [], bold: false, italic: false, cells: 2))
        }
    }

    /// `key`'s pixels, `pad` larger than its cells on every side; nil when
    /// it draws nothing.
    func draw(_ key: TermGlyphKey) -> TermGlyphBitmap? {
        let cells: Int = switch key {
        case let .text(_, _, _, _, cells), let .shape(_, cells): Int(cells)
        case .underline: 1
        }
        let width = cells * metrics.cellWidth + 2 * pad
        let height = metrics.lineHeight + 2 * pad
        guard let context = CGContext(data: nil, width: width, height: height, bitsPerComponent: 8, bytesPerRow: width * 4,
                                      space: CGColorSpaceCreateDeviceRGB(),
                                      bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue)
        else { return nil }
        let white = CGColor(red: 1, green: 1, blue: 1, alpha: 1)
        context.setFillColor(white)
        context.setStrokeColor(white)
        // The cell, in the context's bottom-left coordinates.
        let cell = CGRect(x: pad, y: pad, width: cells * metrics.cellWidth, height: metrics.lineHeight)
        var color = false
        var drew = true
        switch key {
        case let .text(scalar, extra, bold, italic, _):
            (drew, color) = drawText([scalar] + extra, bold: bold, italic: italic, in: context, cell: cell)
        case let .shape(scalar, _):
            drew = TermSprites.draw(scalar, in: context, cell: cell)
        case let .underline(style):
            TermSprites.underline(style, in: context, cell: cell, at: metrics.underline, stroke: metrics.stroke)
        }
        guard drew, let data = context.data else { return nil }
        return TermGlyphBitmap(width: width, height: height, pixels: Data(bytes: data, count: width * height * 4), color: color)
    }

    /// Draws a character's scalars as Core Text sets them, falling back to
    /// other fonts for CJK, symbols, and emoji. ASCII sits where the
    /// monospaced font puts it; anything else is centered in its cells and
    /// shrunk if wider, so it never spills into the next.
    private func drawText(_ scalars: [UInt32], bold: Bool, italic: Bool, in context: CGContext, cell: CGRect) -> (Bool, Bool) {
        var text = String.UnicodeScalarView()
        for value in scalars { if let scalar = Unicode.Scalar(value) { text.append(scalar) } }
        let font = bold ? (italic ? boldItalic : self.bold) : (italic ? self.italic : regular)
        let attributed = NSAttributedString(string: String(text), attributes: [
            NSAttributedString.Key(kCTFontAttributeName as String): font,
            NSAttributedString.Key(kCTForegroundColorAttributeName as String): CGColor(red: 1, green: 1, blue: 1, alpha: 1),
        ])
        let line = CTLineCreateWithAttributedString(attributed)
        let width = CGFloat(CTLineGetTypographicBounds(line, nil, nil, nil))
        guard width > 0 else { return (false, false) }
        let runs = CTLineGetGlyphRuns(line) as? [CTRun] ?? []
        let color = runs.contains { run in
            let attributes = CTRunGetAttributes(run) as NSDictionary
            guard let used = attributes[kCTFontAttributeName], CFGetTypeID(used as CFTypeRef) == CTFontGetTypeID() else {
                return false
            }
            return CTFontGetSymbolicTraits(unsafeBitCast(used as CFTypeRef, to: CTFont.self)).contains(.traitColorGlyphs)
        }
        let baseline = cell.maxY - CGFloat(metrics.baseline)
        let ascii = scalars.count == 1 && scalars[0] < 128
        let scale = ascii ? 1 : min(1, cell.width / width)
        let x = ascii ? cell.minX : cell.minX + (cell.width - width * scale) / 2
        context.saveGState()
        context.translateBy(x: x, y: baseline)
        context.scaleBy(x: scale, y: scale)
        context.textPosition = .zero
        CTLineDraw(line, context)
        context.restoreGState()
        return (true, color)
    }
}
