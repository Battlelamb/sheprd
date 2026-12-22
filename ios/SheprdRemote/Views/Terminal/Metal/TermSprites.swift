import CoreGraphics
import SheprdTerminal

/// Box drawing, block elements, and fancy underlines drawn as shapes on
/// whole pixels across the full cell, as Ghostty draws them, so boxes and
/// bars join between rows; a font's glyph stops short of the line height.
/// Coordinates are Core Graphics': the cell's top is `cell.maxY`.
enum TermSprites {
    /// Whether `scalar` is drawn here rather than by the font.
    static func draws(_ scalar: UInt32) -> Bool {
        (0x2500...0x259F).contains(scalar)
    }

    /// Draws `scalar` filling `cell`; false when it is not one of ours.
    static func draw(_ scalar: UInt32, in context: CGContext, cell: CGRect) -> Bool {
        switch scalar {
        case 0x2580...0x259F:
            block(scalar, in: context, cell: cell)
            return true
        case 0x256D...0x2570:
            arc(scalar, in: context, cell: cell)
            return true
        case 0x2571...0x2573:
            diagonal(scalar, in: context, cell: cell)
            return true
        case 0x2500...0x257F:
            lines(scalar, in: context, cell: cell)
            return true
        default:
            return false
        }
    }

    // MARK: Lines

    /// Each arm's weight, packed up, right, down, left: 0 none, 1 light,
    /// 2 heavy, 3 double. Rounded corners and diagonals are drawn apart.
    private static let arms: [UInt8] = [
        0x11, 0x22, 0x44, 0x88, 0x11, 0x22, 0x44, 0x88, 0x11, 0x22, 0x44, 0x88, 0x14, 0x24, 0x18, 0x28,
        0x05, 0x06, 0x09, 0x0A, 0x50, 0x60, 0x90, 0xA0, 0x41, 0x42, 0x81, 0x82, 0x54, 0x64, 0x94, 0x58,
        0x98, 0xA4, 0x68, 0xA8, 0x45, 0x46, 0x85, 0x49, 0x89, 0x86, 0x4A, 0x8A, 0x15, 0x16, 0x25, 0x26,
        0x19, 0x1A, 0x29, 0x2A, 0x51, 0x52, 0x61, 0x62, 0x91, 0x92, 0xA1, 0xA2, 0x55, 0x56, 0x65, 0x66,
        0x95, 0x59, 0x99, 0x96, 0xA5, 0x5A, 0x69, 0xA6, 0x6A, 0x9A, 0xA9, 0xAA, 0x11, 0x22, 0x44, 0x88,
        0x33, 0xCC, 0x34, 0x1C, 0x3C, 0x07, 0x0D, 0x0F, 0x70, 0xD0, 0xF0, 0x43, 0xC1, 0xC3, 0x74, 0xDC,
        0xFC, 0x47, 0xCD, 0xCF, 0x37, 0x1D, 0x3F, 0x73, 0xD1, 0xF3, 0x77, 0xDD, 0xFF, 0x14, 0x05, 0x41,
        0x50, 0x00, 0x00, 0x00, 0x01, 0x40, 0x10, 0x04, 0x02, 0x80, 0x20, 0x08, 0x21, 0x48, 0x12, 0x84,
    ]

    /// A light line's thickness in pixels for this cell.
    static func light(_ cell: CGRect) -> CGFloat { max(1, (cell.width / 8).rounded()) }

    private static func lines(_ scalar: UInt32, in context: CGContext, cell: CGRect) {
        let packed = arms[Int(scalar - 0x2500)]
        let up = Int(packed >> 6 & 3), right = Int(packed >> 4 & 3), down = Int(packed >> 2 & 3), left = Int(packed & 3)
        let thin = light(cell)
        func thickness(_ weight: Int) -> CGFloat { weight == 2 ? thin * 2 : thin }
        // Centered on whole pixels, whatever the thickness.
        func center(_ start: CGFloat, _ length: CGFloat, _ width: CGFloat) -> CGFloat {
            start + ((length - width) / 2).rounded(.down)
        }
        let vertical = max(up == 3 ? 0 : thickness(up), down == 3 ? 0 : thickness(down))
        let horizontal = max(left == 3 ? 0 : thickness(left), right == 3 ? 0 : thickness(right))
        let midX = cell.minX + (cell.width / 2).rounded(.down)
        let midY = cell.minY + (cell.height / 2).rounded(.down)
        // Double lines: two light lines a light line apart, around the middle.
        let gap = thin
        func doubled(_ middle: CGFloat) -> [CGFloat] {
            [(middle - gap / 2 - thin).rounded(.down), (middle + gap / 2).rounded(.down)]
        }
        var rects: [CGRect] = []
        func vArm(_ weight: Int, from y0: CGFloat, to y1: CGFloat) {
            guard weight > 0 else { return }
            if weight == 3 {
                for x in doubled(midX) {
                    rects.append(CGRect(x: x, y: y0, width: thin, height: y1 - y0))
                }
            } else {
                let width = thickness(weight)
                rects.append(CGRect(x: center(cell.minX, cell.width, width), y: y0, width: width, height: y1 - y0))
            }
        }
        func hArm(_ weight: Int, from x0: CGFloat, to x1: CGFloat) {
            guard weight > 0 else { return }
            if weight == 3 {
                for y in doubled(midY) {
                    rects.append(CGRect(x: x0, y: y, width: x1 - x0, height: thin))
                }
            } else {
                let height = thickness(weight)
                rects.append(CGRect(x: x0, y: center(cell.minY, cell.height, height), width: x1 - x0, height: height))
            }
        }
        // Each arm reaches past the center by half the crossing line, so
        // corners and tees close.
        let reachX = (max(vertical, up == 3 || down == 3 ? gap * 2 + thin : 0) / 2).rounded(.up)
        let reachY = (max(horizontal, left == 3 || right == 3 ? gap * 2 + thin : 0) / 2).rounded(.up)
        vArm(up, from: midY - reachY, to: cell.maxY)
        vArm(down, from: cell.minY, to: midY + reachY)
        hArm(left, from: cell.minX, to: midX + reachX)
        hArm(right, from: midX - reachX, to: cell.maxX)
        let dashes = dashCount(scalar)
        context.saveGState()
        if dashes > 1 {
            // Dashed: cut gaps across the line.
            let horizontalLine = left > 0
            let length = horizontalLine ? cell.width : cell.height
            let step = length / CGFloat(dashes)
            var keep: [CGRect] = []
            for index in 0..<dashes {
                let start = CGFloat(index) * step
                let dash = horizontalLine
                    ? CGRect(x: cell.minX + start, y: cell.minY, width: (step * 0.6).rounded(.up), height: cell.height)
                    : CGRect(x: cell.minX, y: cell.minY + start, width: cell.width, height: (step * 0.6).rounded(.up))
                keep.append(dash)
            }
            context.clip(to: keep)
        }
        context.fill(rects)
        context.restoreGState()
    }

    private static func dashCount(_ scalar: UInt32) -> Int {
        switch scalar {
        case 0x2504...0x2507: 3
        case 0x2508...0x250B: 4
        case 0x254C...0x254F: 2
        default: 1
        }
    }

    /// Rounded corners: a quarter circle joining the two arms.
    private static func arc(_ scalar: UInt32, in context: CGContext, cell: CGRect) {
        let thin = light(cell)
        let x = cell.minX + ((cell.width - thin) / 2).rounded(.down) + thin / 2
        let y = cell.minY + ((cell.height - thin) / 2).rounded(.down) + thin / 2
        let radius = min(cell.width, cell.height) / 2
        let path = CGMutablePath()
        // Toward which edges: right or left, and up or down.
        let (toRight, toUp): (Bool, Bool) = switch scalar {
        case 0x256D: (true, false) // ╭ down and right
        case 0x256E: (false, false) // ╮ down and left
        case 0x256F: (false, true) // ╯ up and left
        default: (true, true) // ╰ up and right
        }
        let edgeX = toRight ? cell.maxX : cell.minX
        let edgeY = toUp ? cell.maxY : cell.minY
        let corner = CGPoint(x: x, y: y)
        path.move(to: CGPoint(x: x, y: edgeY))
        path.addArc(tangent1End: corner, tangent2End: CGPoint(x: edgeX, y: y), radius: radius)
        path.addLine(to: CGPoint(x: edgeX, y: y))
        context.setLineWidth(thin)
        context.setLineCap(.butt)
        context.addPath(path)
        context.strokePath()
    }

    private static func diagonal(_ scalar: UInt32, in context: CGContext, cell: CGRect) {
        context.setLineWidth(light(cell))
        if scalar != 0x2572 {
            context.move(to: CGPoint(x: cell.minX, y: cell.minY))
            context.addLine(to: CGPoint(x: cell.maxX, y: cell.maxY))
        }
        if scalar != 0x2571 {
            context.move(to: CGPoint(x: cell.minX, y: cell.maxY))
            context.addLine(to: CGPoint(x: cell.maxX, y: cell.minY))
        }
        context.strokePath()
    }

    // MARK: Blocks

    /// Block elements and shades, as `TerminalScreen.block` paints them,
    /// plus the quadrants.
    private static func block(_ scalar: UInt32, in context: CGContext, cell: CGRect) {
        let w = cell.width, h = cell.height
        func part(_ x: CGFloat, _ y: CGFloat, _ width: CGFloat, _ height: CGFloat) -> CGRect {
            // Fractions from the top-left, as the terminal reads them.
            let left = (cell.minX + w * x).rounded(), right = (cell.minX + w * (x + width)).rounded()
            let top = (cell.maxY - h * y).rounded(), bottom = (cell.maxY - h * (y + height)).rounded()
            return CGRect(x: left, y: bottom, width: right - left, height: top - bottom)
        }
        let upperLeft = part(0, 0, 0.5, 0.5), upperRight = part(0.5, 0, 0.5, 0.5)
        let lowerLeft = part(0, 0.5, 0.5, 0.5), lowerRight = part(0.5, 0.5, 0.5, 0.5)
        var shade: CGFloat = 1
        let rects: [CGRect] = switch scalar {
        case 0x2580: [part(0, 0, 1, 0.5)]
        case 0x2581...0x2587:
            [part(0, 1 - CGFloat(scalar - 0x2580) / 8, 1, CGFloat(scalar - 0x2580) / 8)]
        case 0x2588: [cell]
        case 0x2589...0x258F: [part(0, 0, CGFloat(0x2590 - scalar) / 8, 1)]
        case 0x2590: [part(0.5, 0, 0.5, 1)]
        case 0x2591...0x2593:
            {
                shade = CGFloat(scalar - 0x2590) / 4
                return [cell]
            }()
        case 0x2594: [part(0, 0, 1, 0.125)]
        case 0x2595: [part(0.875, 0, 0.125, 1)]
        case 0x2596: [lowerLeft]
        case 0x2597: [lowerRight]
        case 0x2598: [upperLeft]
        case 0x2599: [upperLeft, lowerLeft, lowerRight]
        case 0x259A: [upperLeft, lowerRight]
        case 0x259B: [upperLeft, upperRight, lowerLeft]
        case 0x259C: [upperLeft, upperRight, lowerRight]
        case 0x259D: [upperRight]
        case 0x259E: [upperRight, lowerLeft]
        default: [upperRight, lowerLeft, lowerRight]
        }
        context.saveGState()
        context.setAlpha(shade)
        context.fill(rects)
        context.restoreGState()
    }

    // MARK: Underlines

    /// Curly, dotted, and dashed underlines across one cell; single and
    /// double are plain quads in the renderer. `top` counts from the cell's
    /// top, in pixels.
    static func underline(_ style: TermUnderline, in context: CGContext, cell: CGRect, at top: Int, stroke: Int) {
        let thickness = CGFloat(stroke)
        let y = cell.maxY - CGFloat(top) - thickness / 2
        switch style {
        case .curly:
            let amplitude = max(thickness, (cell.height / 12).rounded())
            let path = CGMutablePath()
            path.move(to: CGPoint(x: cell.minX, y: y))
            let steps = 12
            for step in 1...steps {
                let fraction = CGFloat(step) / CGFloat(steps)
                path.addLine(to: CGPoint(x: cell.minX + cell.width * fraction,
                                         y: y + amplitude * sin(fraction * 2 * .pi)))
            }
            context.setLineWidth(thickness)
            context.addPath(path)
            context.strokePath()
        case .dotted:
            var x = cell.minX
            while x < cell.maxX {
                context.fill(CGRect(x: x, y: y - thickness / 2, width: thickness, height: thickness))
                x += thickness * 2
            }
        case .dashed:
            let dash = (cell.width / 2 - thickness).rounded(.down)
            context.fill([CGRect(x: cell.minX, y: y - thickness / 2, width: dash, height: thickness),
                          CGRect(x: cell.midX, y: y - thickness / 2, width: dash, height: thickness)])
        case .none, .single, .double:
            context.fill(CGRect(x: cell.minX, y: y - thickness / 2, width: cell.width, height: thickness))
        }
    }
}
