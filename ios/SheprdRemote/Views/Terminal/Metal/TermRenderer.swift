import Metal
import QuartzCore
import SheprdTerminal
import UIKit

/// One quad of the frame, laid out as `TermQuad` in `TermShaders`.
struct TermQuad {
    var origin: SIMD2<Float>
    var size: SIMD2<Float>
    var color: SIMD4<Float>
    var uvOrigin = SIMD2<Float>.zero
    var uvSize = SIMD2<Float>.zero
    /// 0 fill, 1 tinted mask, 2 color glyph.
    var mode: UInt32 = 0
}

/// `TermUniforms` in `TermShaders`.
struct TermUniforms {
    var viewport: SIMD2<Float>
    var scroll: Float
    var atlas: SIMD2<Float>
}

/// What a frame shows: the viewport's rows, the row below them that smooth
/// scrolling uncovers, the cursor, and the default colors.
struct TermScene {
    var rows: [TermGridRow] = []
    var below: TermGridRow?
    var cursor = TermCursor()
    /// Off for the half of a blink that hides the cursor.
    var cursorShown = true
    var foreground = TermRGB(220, 220, 220)
    var background = TermRGB(18, 18, 23)
    /// The theme's: the selection and its text, and the text under a block
    /// cursor of the theme's own color.
    var theme = TermTheme.named(nil)
}

/// Draws a terminal with Metal: every cell's background, glyph, and
/// decoration, the selection, and the cursor are instanced quads drawn in
/// one call, backgrounds first. Building the quads happens only when the
/// screen changed; a scroll alone re-encodes the same quads with a new
/// offset.
@MainActor
final class TermRenderer {
    let device: MTLDevice
    let atlas: TermGlyphAtlas
    private let queue: MTLCommandQueue
    private let pipeline: MTLRenderPipelineState
    private var quads: [TermQuad] = []
    private var background = SIMD4<Float>(0, 0, 0, 1)
    /// Three buffers in flight, so the CPU never writes one the GPU reads.
    private var buffers: [MTLBuffer?] = [nil, nil, nil]
    private var next = 0
    private let inFlight = DispatchSemaphore(value: 3)
    static let selection = SIMD4<Float>(0.25, 0.5, 1, 0.38)

    init?(metrics: TermCellMetrics) {
        guard let device = MTLCreateSystemDefaultDevice(), let queue = device.makeCommandQueue(),
              let library = try? TermShaders.library(on: device),
              let atlas = TermGlyphAtlas(device: device, metrics: metrics)
        else { return nil }
        let descriptor = MTLRenderPipelineDescriptor()
        descriptor.vertexFunction = library.makeFunction(name: "term_vertex")
        descriptor.fragmentFunction = library.makeFunction(name: "term_fragment")
        let attachment = descriptor.colorAttachments[0]
        attachment?.pixelFormat = .bgra8Unorm
        attachment?.isBlendingEnabled = true
        attachment?.sourceRGBBlendFactor = .one
        attachment?.sourceAlphaBlendFactor = .one
        attachment?.destinationRGBBlendFactor = .oneMinusSourceAlpha
        attachment?.destinationAlphaBlendFactor = .oneMinusSourceAlpha
        guard let pipeline = try? device.makeRenderPipelineState(descriptor: descriptor) else { return nil }
        self.device = device
        self.queue = queue
        self.pipeline = pipeline
        self.atlas = atlas
    }

    var metrics: TermCellMetrics { atlas.metrics }
    var quadCount: Int { quads.count }
    /// The rows the built quads leave a gap in, for a glyph still being
    /// drawn or one the atlas has no room for.
    private(set) var incomplete: Set<Int> = []

    // MARK: Building

    /// Builds the quads for `scene`; again if the atlas filled up and
    /// started over midway, so no quad points at a stale glyph.
    func build(_ scene: TermScene) {
        let generation = atlas.generation
        quads = makeQuads(scene)
        if atlas.generation != generation { quads = makeQuads(scene) }
        atlas.fetch()
        background = Self.color(scene.background)
    }

    private func makeQuads(_ scene: TermScene) -> [TermQuad] {
        let cellWidth = Float(metrics.cellWidth), lineHeight = Float(metrics.lineHeight)
        let pad = Float(atlas.pad)
        var backs: [TermQuad] = [], glyphs: [TermQuad] = [], decorations: [TermQuad] = [], marks: [TermQuad] = []
        var cursor = scene.cursor
        cursor.visible = cursor.visible && scene.cursorShown
        let cursorColor = Self.color(cursor.color ?? scene.foreground)
        let block = cursor.visible && (cursor.shape == .block)
        // Not under a color the program gave the cursor, which the theme's
        // text may not read on.
        let cursorText = cursor.color == TermRGB(hex: scene.theme.cursor) ? TermRGB(hex: scene.theme.cursorText) : nil
        let selection = scene.theme.selection.map { Self.color(TermRGB(hex: $0)) } ?? Self.selection
        let selectionText = scene.theme.selectionText.map { TermRGB(hex: $0) }
        var all = scene.rows
        if let below = scene.below { all.append(below) }
        incomplete.removeAll(keepingCapacity: true)
        for (index, row) in all.enumerated() {
            let y = Float(index) * lineHeight
            let misses = atlas.misses
            defer { if atlas.misses != misses { incomplete.insert(index) } }
            if let selected = row.selected {
                marks.append(TermQuad(origin: SIMD2(Float(selected.lowerBound) * cellWidth, y),
                                      size: SIMD2(Float(selected.count) * cellWidth, lineHeight), color: selection))
            }
            for (column, cell) in row.cells.enumerated() {
                let x = Float(column) * cellWidth
                let inverse = cell.style.contains(.inverse)
                var ink = cell.foreground ?? scene.foreground
                var paper = cell.background
                if inverse {
                    let swapped = paper ?? scene.background
                    paper = ink
                    ink = swapped
                }
                if let selectionText, row.selected?.contains(column) == true { ink = selectionText }
                let span: Float = cell.width == .wide ? 2 : 1
                if let paper {
                    let color = Self.color(paper)
                    // One quad for a run of the same background.
                    if let last = backs.last, last.color == color, last.origin.y == y,
                       last.origin.x + last.size.x == x {
                        backs[backs.count - 1].size.x += cellWidth * span
                    } else {
                        backs.append(TermQuad(origin: SIMD2(x, y), size: SIMD2(cellWidth * span, lineHeight), color: color))
                    }
                }
                guard cell.width != .spacerTail, cell.width != .spacerHead else { continue }
                let underCursor = block && index < scene.rows.count && cursor.row == index && cursor.column == column
                var color = Self.color(underCursor ? (cursorText ?? cell.background ?? scene.background) : ink)
                if cell.style.contains(.faint) { color.w = 0.6 }
                if !cell.style.contains(.invisible), let slot = atlas.slot(for: cell) {
                    glyphs.append(TermQuad(origin: SIMD2(x - pad, y - pad), size: slot.size, color: color,
                                           uvOrigin: slot.origin, uvSize: slot.size, mode: slot.color ? 2 : 1))
                }
                decorate(cell, at: SIMD2(x, y), width: cellWidth * span, color: Self.color(cell.underlineColor ?? ink),
                         ink: color, into: &decorations)
            }
        }
        var cursorQuads: [TermQuad] = []
        if cursor.visible, let row = cursor.row, let column = cursor.column, row < scene.rows.count {
            let wide = scene.rows[row].cells.indices.contains(column) && scene.rows[row].cells[column].width == .wide
            let x = Float(column - (cursor.wideTail ? 1 : 0)) * cellWidth, y = Float(row) * lineHeight
            let width = cellWidth * (wide ? 2 : 1)
            let stroke = Float(max(1, metrics.stroke * 2))
            switch cursor.shape {
            case .block:
                // Under the glyphs, which draw over it in the background color.
                backs.append(TermQuad(origin: SIMD2(x, y), size: SIMD2(width, lineHeight), color: cursorColor))
            case .bar:
                cursorQuads.append(TermQuad(origin: SIMD2(x, y), size: SIMD2(stroke, lineHeight), color: cursorColor))
            case .underline:
                cursorQuads.append(TermQuad(origin: SIMD2(x, y + lineHeight - stroke), size: SIMD2(width, stroke), color: cursorColor))
            case .hollowBlock:
                cursorQuads += [
                    TermQuad(origin: SIMD2(x, y), size: SIMD2(width, stroke), color: cursorColor),
                    TermQuad(origin: SIMD2(x, y + lineHeight - stroke), size: SIMD2(width, stroke), color: cursorColor),
                    TermQuad(origin: SIMD2(x, y), size: SIMD2(stroke, lineHeight), color: cursorColor),
                    TermQuad(origin: SIMD2(x + width - stroke, y), size: SIMD2(stroke, lineHeight), color: cursorColor),
                ]
            }
        }
        return backs + marks + glyphs + decorations + cursorQuads
    }

    /// Underlines, strikethrough, and overline.
    private func decorate(_ cell: TermGridCell, at origin: SIMD2<Float>, width: Float, color: SIMD4<Float>,
                          ink: SIMD4<Float>, into quads: inout [TermQuad]) {
        let stroke = Float(metrics.stroke)
        let underline = origin.y + Float(metrics.underline)
        switch cell.underline {
        case .none:
            break
        case .single:
            quads.append(TermQuad(origin: SIMD2(origin.x, underline), size: SIMD2(width, stroke), color: color))
        case .double:
            quads.append(TermQuad(origin: SIMD2(origin.x, underline - stroke), size: SIMD2(width, stroke), color: color))
            quads.append(TermQuad(origin: SIMD2(origin.x, underline + stroke), size: SIMD2(width, stroke), color: color))
        case .curly, .dotted, .dashed:
            if let slot = atlas.slot(for: cell.underline) {
                let pad = Float(atlas.pad)
                for step in 0..<Int(width / Float(metrics.cellWidth)) {
                    quads.append(TermQuad(origin: SIMD2(origin.x + Float(step * metrics.cellWidth) - pad, origin.y - pad),
                                          size: slot.size, color: color, uvOrigin: slot.origin, uvSize: slot.size, mode: 1))
                }
            }
        }
        if cell.style.contains(.strikethrough) {
            let middle = origin.y + Float(metrics.baseline) - Float(metrics.lineHeight) * 0.28
            quads.append(TermQuad(origin: SIMD2(origin.x, middle.rounded()), size: SIMD2(width, stroke), color: ink))
        }
        if cell.style.contains(.overline) {
            quads.append(TermQuad(origin: origin, size: SIMD2(width, stroke), color: ink))
        }
    }

    static func color(_ rgb: TermRGB) -> SIMD4<Float> {
        SIMD4(Float(rgb.r) / 255, Float(rgb.g) / 255, Float(rgb.b) / 255, 1)
    }

    // MARK: Drawing

    /// Encodes the built quads into `layer`'s next drawable, the rows moved
    /// up `scroll` pixels. Returns how long that took, without the time
    /// spent waiting for a free buffer or drawable, which is the display's
    /// back-pressure rather than work; nil when none was free. `shown` hears
    /// when the frame reached the display, zero if it never did, on Metal's
    /// thread.
    func draw(in layer: CAMetalLayer, scroll: Float, shown: (@Sendable (CFTimeInterval) -> Void)? = nil) -> TimeInterval? {
        guard layer.drawableSize.width > 0, inFlight.wait(timeout: .now() + .milliseconds(50)) == .success else {
            return nil
        }
        guard let drawable = layer.nextDrawable(), let commands = queue.makeCommandBuffer() else {
            inFlight.signal()
            return nil
        }
        let start = CACurrentMediaTime()
        let pass = MTLRenderPassDescriptor()
        pass.colorAttachments[0].texture = drawable.texture
        pass.colorAttachments[0].loadAction = .clear
        pass.colorAttachments[0].storeAction = .store
        pass.colorAttachments[0].clearColor = MTLClearColor(red: Double(background.x), green: Double(background.y),
                                                            blue: Double(background.z), alpha: 1)
        guard let encoder = commands.makeRenderCommandEncoder(descriptor: pass) else {
            inFlight.signal()
            return nil
        }
        if !quads.isEmpty, let buffer = buffer(for: quads.count) {
            quads.withUnsafeBytes { bytes in
                if let base = bytes.baseAddress { buffer.contents().copyMemory(from: base, byteCount: bytes.count) }
            }
            var uniforms = TermUniforms(
                viewport: SIMD2(Float(layer.drawableSize.width), Float(layer.drawableSize.height)), scroll: scroll,
                atlas: SIMD2(Float(TermGlyphAtlas.size), Float(TermGlyphAtlas.size))
            )
            encoder.setRenderPipelineState(pipeline)
            encoder.setVertexBuffer(buffer, offset: 0, index: 0)
            encoder.setVertexBytes(&uniforms, length: MemoryLayout<TermUniforms>.stride, index: 1)
            encoder.setFragmentTexture(atlas.texture, index: 0)
            encoder.drawPrimitives(type: .triangleStrip, vertexStart: 0, vertexCount: 4, instanceCount: quads.count)
        }
        encoder.endEncoding()
        let semaphore = inFlight
        commands.addCompletedHandler { _ in semaphore.signal() }
        if let shown {
            #if targetEnvironment(simulator)
            // The simulator does not say when; done drawing is near enough.
            commands.addCompletedHandler { _ in shown(CACurrentMediaTime()) }
            #else
            drawable.addPresentedHandler { shown($0.presentedTime) }
            #endif
        }
        commands.present(drawable)
        commands.commit()
        return CACurrentMediaTime() - start
    }

    /// The next buffer of the ring, grown to hold `count` quads.
    private func buffer(for count: Int) -> MTLBuffer? {
        let length = count * MemoryLayout<TermQuad>.stride
        defer { next = (next + 1) % buffers.count }
        if let existing = buffers[next], existing.length >= length { return existing }
        // Room to grow, so a busier screen does not allocate every frame.
        let made = device.makeBuffer(length: max(length * 3 / 2, 64 * 1024), options: .storageModeShared)
        buffers[next] = made
        return made
    }
}
