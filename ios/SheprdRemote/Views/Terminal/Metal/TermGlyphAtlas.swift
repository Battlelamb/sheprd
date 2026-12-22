import CoreText
import Metal
import SheprdTerminal
import UIKit

/// The cell grid in pixels, from the font: whole pixels, so cells, block
/// elements, and box lines meet without seams.
struct TermCellMetrics: Equatable, Sendable {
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

/// Glyphs rasterized once (`TermGlyphRasterizer`) into one texture the
/// renderer samples.
///
/// ASCII and drawn shapes are rasterized at once, on first use. Anything
/// else may need another font, and the first CJK character or emoji takes
/// Core Text tens of milliseconds, so those are drawn on a background queue:
/// a frame leaves their cells blank, and `onArrival` asks for another when
/// they are ready, a frame or two later.
@MainActor
final class TermGlyphAtlas {
    struct Slot {
        var origin: SIMD2<Float>
        var size: SIMD2<Float>
        /// An emoji: draw its own colors, not tinted.
        var color: Bool
    }

    static let size = 2048
    /// The most glyphs waiting to be drawn. Output picks them, so it must
    /// not be able to queue more than a screen or two; ones past it are
    /// asked for again by the next frame.
    static let mostPending = 1024
    /// Glyphs handed back at a time, so the first show without the rest.
    private nonisolated static let batch = 24

    let texture: MTLTexture
    var metrics: TermCellMetrics { rasterizer.metrics }
    var pad: Int { rasterizer.pad }
    /// New glyphs are in the texture: build and draw the frame again.
    var onArrival: (() -> Void)?
    /// Bumped each time the atlas fills and starts over, so a frame built
    /// with older slots is built again.
    private(set) var generation = 0
    /// Counts the times a glyph that draws something was asked for and is
    /// not in the texture, so a frame knows which rows it leaves gaps in.
    private(set) var misses = 0
    private let rasterizer: TermGlyphRasterizer
    private let queue = DispatchQueue(label: "so.pen.herdr.remote.term-glyphs", qos: .userInitiated)
    private var slots: [TermGlyphKey: Slot?] = [:]
    /// ASCII by style (bold, italic), the common case, without hashing.
    private var ascii = [Slot??](repeating: nil, count: 128 * 4)
    private var cursor = (x: 0, y: 0)
    /// Being drawn, and those of them not handed to the queue yet.
    private var pending: Set<TermGlyphKey> = []
    private var wanted: [TermGlyphKey] = []
    /// Whether the texture already started over for what shows now.
    private var startedOver = false
    /// Those the full texture had no room for, asked for again once what
    /// shows changes: unlike a glyph that draws nothing, never cached.
    private var unplaced: Set<TermGlyphKey> = []

    init?(device: MTLDevice, metrics: TermCellMetrics) {
        let descriptor = MTLTextureDescriptor.texture2DDescriptor(
            pixelFormat: .rgba8Unorm, width: Self.size, height: Self.size, mipmapped: false
        )
        descriptor.usage = .shaderRead
        descriptor.storageMode = .shared
        guard let texture = device.makeTexture(descriptor: descriptor) else { return nil }
        self.texture = texture
        let rasterizer = TermGlyphRasterizer(metrics: metrics)
        self.rasterizer = rasterizer
        queue.async { rasterizer.warm() }
    }

    /// The slot for a cell's character; nil for a blank, or one still being
    /// drawn. Slots are `pad` larger than the cells on every side.
    func slot(for cell: TermGridCell) -> Slot? {
        guard cell.scalar > 32 else { return nil }
        let bold = cell.style.contains(.bold)
        let italic = cell.style.contains(.italic)
        let styleIndex = (bold ? 1 : 0) + (italic ? 2 : 0)
        if cell.scalar < 128, cell.extra.isEmpty {
            let index = Int(cell.scalar) * 4 + styleIndex
            if let cached = ascii[index] { return cached }
            let key = TermGlyphKey.text(scalar: cell.scalar, extra: [], bold: bold, italic: italic, cells: 1)
            guard let drawn = draw(key) else { return nil }
            ascii[index] = drawn
            return drawn
        }
        let cells: UInt8 = cell.width == .wide ? 2 : 1
        guard cell.extra.isEmpty, TermSprites.draws(cell.scalar) else {
            return later(.text(scalar: cell.scalar, extra: cell.extra, bold: bold, italic: italic, cells: cells))
        }
        return now(.shape(scalar: cell.scalar, cells: cells))
    }

    func slot(for underline: TermUnderline) -> Slot? { now(.underline(underline)) }

    /// What shows changed, so a full texture may start over for it.
    func contentChanged() {
        startedOver = false
        unplaced.removeAll(keepingCapacity: true)
    }

    private func now(_ key: TermGlyphKey) -> Slot? {
        if let cached = slots[key] { return cached }
        guard let drawn = draw(key) else { return nil }
        slots[key] = drawn
        return drawn
    }

    /// Draws `key` at once: its slot, `.some(nil)` when it draws nothing,
    /// and nil when the texture has no room for it.
    private func draw(_ key: TermGlyphKey) -> Slot?? {
        guard !unplaced.contains(key) else {
            misses += 1
            return nil
        }
        guard let bitmap = rasterizer.draw(key) else { return .some(nil) }
        guard let slot = add(bitmap) else {
            unplaced.insert(key)
            misses += 1
            return nil
        }
        return .some(slot)
    }

    private func later(_ key: TermGlyphKey) -> Slot? {
        if let cached = slots[key] { return cached }
        misses += 1
        if !unplaced.contains(key), pending.count < Self.mostPending, pending.insert(key).inserted { wanted.append(key) }
        return nil
    }

    /// Starts drawing the glyphs the frame just built is missing.
    func fetch() {
        guard !wanted.isEmpty else { return }
        let keys = wanted
        wanted = []
        let rasterizer = rasterizer
        queue.async { [weak self] in
            for start in stride(from: 0, to: keys.count, by: Self.batch) {
                // The terminal closed, or took another font size.
                guard self != nil else { return }
                let drawn = keys[start..<min(start + Self.batch, keys.count)].map { ($0, rasterizer.draw($0)) }
                DispatchQueue.main.async { self?.arrived(drawn) }
            }
        }
    }

    private func arrived(_ drawn: [(TermGlyphKey, TermGlyphBitmap?)]) {
        var added = false
        for (key, bitmap) in drawn {
            pending.remove(key)
            guard let bitmap else {
                // Draws nothing: never asked for again.
                slots[key] = .some(nil)
                continue
            }
            guard let slot = add(bitmap) else {
                unplaced.insert(key)
                continue
            }
            slots[key] = slot
            added = true
        }
        if added { onArrival?() }
    }

    /// Nil when the texture has no room.
    private func add(_ bitmap: TermGlyphBitmap) -> Slot? {
        guard let origin = place(width: bitmap.width, height: bitmap.height) else { return nil }
        bitmap.pixels.withUnsafeBytes { bytes in
            guard let base = bytes.baseAddress else { return }
            texture.replace(region: MTLRegionMake2D(origin.x, origin.y, bitmap.width, bitmap.height), mipmapLevel: 0,
                            withBytes: base, bytesPerRow: bitmap.width * 4)
        }
        return Slot(origin: SIMD2(Float(origin.x), Float(origin.y)),
                    size: SIMD2(Float(bitmap.width), Float(bitmap.height)), color: bitmap.color)
    }

    /// A shelf for a slot of this size; when the texture is full it starts
    /// over, and `generation` tells the renderer to build its frame again.
    /// Only once for the same content: a screen with more characters than
    /// the texture holds would otherwise start over for ever.
    private func place(width: Int, height: Int) -> (x: Int, y: Int)? {
        guard width <= Self.size, height <= Self.size else { return nil }
        if cursor.x + width > Self.size {
            cursor = (0, cursor.y + height)
        }
        if cursor.y + height > Self.size {
            guard !startedOver else { return nil }
            startedOver = true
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
