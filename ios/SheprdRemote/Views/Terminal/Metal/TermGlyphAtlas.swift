import CoreText
import Metal
import SheprdTerminal
import UIKit

/// The cell grid in pixels, from the font: whole pixels, so cells, block
/// elements, and box lines meet without seams.
struct TermCellMetrics: Equatable {
    /// Points per pixel's inverse: the screen's scale.
    var scale: CGFloat
    var fontSize: CGFloat
    var cellWidth: Int
    var lineHeight: Int
    /// From the cell's top to the text's baseline.
    var baseline: Int
    /// Where underlines go, from the cell's top, and how thick.
    var underline: Int
    var stroke: Int

    init(fontSize: CGFloat, scale: CGFloat) {
        let font = UIFont.monospacedSystemFont(ofSize: fontSize, weight: .regular)
        self.scale = scale
        self.fontSize = fontSize
        let advance = ("M" as NSString).size(withAttributes: [.font: font]).width
        cellWidth = max(1, Int((advance * scale).rounded()))
        lineHeight = max(1, Int((font.lineHeight * scale).rounded()))
        let ascent = font.ascender * scale
        let descent = -font.descender * scale
        let room = CGFloat(lineHeight) - ascent - descent
        baseline = Int((room / 2 + ascent).rounded())
        let ctFont = font as CTFont
        stroke = max(1, Int((CTFontGetUnderlineThickness(ctFont) * scale).rounded()))
        underline = min(lineHeight - stroke, baseline + max(1, Int((-CTFontGetUnderlinePosition(ctFont) * scale).rounded())))
    }

    /// The font size whose cells put `columns` across `width` points and,
    /// given `rows`, those rows down `height` points.
    static func fontSize(fitting columns: Int, in width: CGFloat, rows: Int = 0, height: CGFloat = .infinity) -> CGFloat {
        guard columns > 0, width > 0 else { return 12 }
        let font = UIFont.monospacedSystemFont(ofSize: 100, weight: .regular)
        let ratio = ("M" as NSString).size(withAttributes: [.font: font]).width / 100
        var size = width / (CGFloat(columns) * ratio)
        if rows > 0, height.isFinite { size = min(size, height / (CGFloat(rows) * font.lineHeight / 100)) }
        return max(4, min(28, size))
    }

    var cellSize: CGSize { CGSize(width: CGFloat(cellWidth) / scale, height: CGFloat(lineHeight) / scale) }
}

/// Glyphs rasterized once with Core Text into one texture the renderer
/// samples: text white, so the shader tints it; emoji in their own colors.
/// Box drawing, block elements, and curly, dotted, and dashed underlines
/// are drawn as shapes filling the whole cell, as `TerminalScreen` paints
/// blocks, so they join across rows the font's glyphs would leave gaps in.
@MainActor
final class TermGlyphAtlas {
    struct Slot {
        var origin: SIMD2<Float>
        var size: SIMD2<Float>
        /// An emoji: draw its own colors, not tinted.
        var color: Bool
    }

    enum Key: Hashable {
        case text(scalar: UInt32, extra: [UInt32], bold: Bool, italic: Bool, cells: UInt8)
        case shape(scalar: UInt32, cells: UInt8)
        case underline(TermUnderline)
    }

    static let size = 2048
    let texture: MTLTexture
    let metrics: TermCellMetrics
    /// Room around each cell for glyphs that overhang it, italics mostly.
    let pad: Int
    /// Bumped each time the atlas fills and starts over, so a frame built
    /// with older slots is built again.
    private(set) var generation = 0
    private var slots: [Key: Slot?] = [:]
    /// ASCII by style (bold, italic), the common case, without hashing.
    private var ascii = [Slot??](repeating: nil, count: 128 * 4)
    private var cursor = (x: 0, y: 0)
    private let regular, bold, italic, boldItalic: CTFont

    init?(device: MTLDevice, metrics: TermCellMetrics) {
        let descriptor = MTLTextureDescriptor.texture2DDescriptor(
            pixelFormat: .rgba8Unorm, width: Self.size, height: Self.size, mipmapped: false
        )
        descriptor.usage = .shaderRead
        descriptor.storageMode = .shared
        guard let texture = device.makeTexture(descriptor: descriptor) else { return nil }
        self.texture = texture
        self.metrics = metrics
        pad = max(2, metrics.lineHeight / 4)
        let size = metrics.fontSize * metrics.scale
        regular = UIFont.monospacedSystemFont(ofSize: size, weight: .regular) as CTFont
        bold = UIFont.monospacedSystemFont(ofSize: size, weight: .bold) as CTFont
        italic = CTFontCreateCopyWithSymbolicTraits(regular, 0, nil, .traitItalic, .traitItalic) ?? regular
        boldItalic = CTFontCreateCopyWithSymbolicTraits(bold, 0, nil, .traitItalic, .traitItalic) ?? bold
    }

    /// The slot for a cell's character, rasterized on first use; nil for a
    /// blank. Slots are `pad` larger than the cells on every side.
    func slot(for cell: TermGridCell) -> Slot? {
        guard cell.scalar > 32 else { return nil }
        let bold = cell.style.contains(.bold)
        let italic = cell.style.contains(.italic)
        let styleIndex = (bold ? 1 : 0) + (italic ? 2 : 0)
        if cell.scalar < 128, cell.extra.isEmpty {
            let index = Int(cell.scalar) * 4 + styleIndex
            if let cached = ascii[index] { return cached }
            let slot = rasterize(.text(scalar: cell.scalar, extra: [], bold: bold, italic: italic, cells: 1))
            ascii[index] = .some(slot)
            return slot
        }
        let cells: UInt8 = cell.width == .wide ? 2 : 1
        let key: Key = cell.extra.isEmpty && TermSprites.draws(cell.scalar)
            ? .shape(scalar: cell.scalar, cells: cells)
            : .text(scalar: cell.scalar, extra: cell.extra, bold: bold, italic: italic, cells: cells)
        if let cached = slots[key] { return cached }
        let slot = rasterize(key)
        slots[key] = .some(slot)
        return slot
    }

    func slot(for underline: TermUnderline) -> Slot? {
        let key = Key.underline(underline)
        if let cached = slots[key] { return cached }
        let slot = rasterize(key)
        slots[key] = .some(slot)
        return slot
    }

    // MARK: Rasterizing

    private func rasterize(_ key: Key) -> Slot? {
        let cells: Int = switch key {
        case let .text(_, _, _, _, cells), let .shape(_, cells): Int(cells)
        case .underline: 1
        }
        let width = cells * metrics.cellWidth + 2 * pad
        let height = metrics.lineHeight + 2 * pad
        guard let origin = place(width: width, height: height),
              let context = CGContext(data: nil, width: width, height: height, bitsPerComponent: 8, bytesPerRow: width * 4,
                                      space: CGColorSpaceCreateDeviceRGB(),
                                      bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue)
        else { return nil }
        context.setFillColor(UIColor.white.cgColor)
        context.setStrokeColor(UIColor.white.cgColor)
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
        texture.replace(region: MTLRegionMake2D(origin.x, origin.y, width, height), mipmapLevel: 0,
                        withBytes: data, bytesPerRow: width * 4)
        return Slot(origin: SIMD2(Float(origin.x), Float(origin.y)), size: SIMD2(Float(width), Float(height)), color: color)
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
            NSAttributedString.Key(kCTForegroundColorAttributeName as String): UIColor.white.cgColor,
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

    /// A shelf for a slot of this size; when the texture is full it starts
    /// over, and `generation` tells the renderer to build its frame again.
    private func place(width: Int, height: Int) -> (x: Int, y: Int)? {
        guard width <= Self.size, height <= Self.size else { return nil }
        if cursor.x + width > Self.size {
            cursor = (0, cursor.y + height)
        }
        if cursor.y + height > Self.size {
            slots.removeAll(keepingCapacity: true)
            ascii = [Slot??](repeating: nil, count: 128 * 4)
            cursor = (0, 0)
            generation += 1
        }
        let origin = cursor
        cursor.x += width
        return origin
    }
}
