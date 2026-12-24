import MoonKit
import SwiftUI
import UIKit

/// Shared fonts, resolved colors, pre-rendered SF Symbol bitmaps, and compiled
/// row layouts for rendering MoonFrame `Node` trees natively in UIKit.
@MainActor
final class MoonNodeStyle {
    let traits: UITraitCollection
    let stylesheet: Stylesheet
    let dark: Bool
    let art: HomeRowArt
    let chevronImage: UIImage?
    let bodyFont: UIFont
    let singleLineParagraph: NSParagraphStyle
    let multiLineParagraph: NSParagraphStyle

    private var fontCache: [FontKey: UIFont] = [:]
    private var colorCache: [String: UIColor] = [:]
    private var symbolCache: [SymbolKey: UIImage] = [:]
    private var layoutCache: [LayoutKey: MoonNodeLayout] = [:]

    init(traits: UITraitCollection, stylesheet: Stylesheet) {
        self.traits = traits
        self.stylesheet = stylesheet
        self.dark = traits.userInterfaceStyle == .dark
        self.art = HomeRowArt(traits: traits)
        self.bodyFont = .preferredFont(forTextStyle: .body, compatibleWith: traits)
        let cap = UIFont.preferredFont(forTextStyle: .caption1, compatibleWith: traits)
        self.chevronImage = art.painted("chevron.right", font: cap, color: .tertiaryLabel, weight: .semibold)
        let single = NSMutableParagraphStyle()
        single.lineBreakMode = .byTruncatingTail
        self.singleLineParagraph = single
        let multi = NSMutableParagraphStyle()
        multi.lineBreakMode = .byWordWrapping
        self.multiLineParagraph = multi
    }

    func layout(for node: Node, width: CGFloat) -> MoonNodeLayout {
        let rounded = width.rounded()
        let key = LayoutKey(digest: node.digest, width: rounded)
        if let cached = layoutCache[key] { return cached }
        let built = MoonNodeLayout.compile(node, width: width, style: self)
        if layoutCache.count > 128 { layoutCache.removeAll(keepingCapacity: true) }
        layoutCache[key] = built
        return built
    }

    func font(for rule: StyleRule, digits: Bool = false) -> UIFont {
        let key = FontKey(size: rule.size, font: rule.font, weight: rule.weight, design: rule.design, digits: digits)
        if let cached = fontCache[key] { return cached }

        let weight = Self.uiWeight(rule.weight)
        let design = Self.uiDesign(rule.design)
        var base: UIFont
        if let size = rule.size {
            base = .systemFont(ofSize: CGFloat(size), weight: weight ?? .regular)
        } else {
            let textStyle = Self.uiTextStyle(rule.font) ?? .body
            let preferred = UIFont.preferredFont(forTextStyle: textStyle, compatibleWith: traits)
            if let weight {
                base = Self.weighted(preferred, weight)
            } else {
                base = preferred
            }
        }
        if let design, let descriptor = base.fontDescriptor.withDesign(design) {
            base = UIFont(descriptor: descriptor, size: base.pointSize)
        }
        if digits {
            base = .monospacedDigitSystemFont(ofSize: base.pointSize, weight: weight ?? .regular)
        }
        fontCache[key] = base
        return base
    }

    func color(_ value: String?) -> UIColor? {
        guard let value, !value.isEmpty else { return nil }
        if let cached = colorCache[value] { return cached }
        let resolved = resolveColor(value)?.resolvedColor(with: traits)
        if let resolved {
            if colorCache.count > 256 { colorCache.removeAll(keepingCapacity: true) }
            colorCache[value] = resolved
        }
        return resolved
    }

    func symbol(_ name: String, rule: StyleRule) -> UIImage? {
        let font = self.font(for: rule)
        let tint = color(rule.color) ?? UIColor.label.resolvedColor(with: traits)
        let weight = Self.symbolWeight(rule.weight)
        let key = SymbolKey(name: name, fontSize: font.pointSize.rounded(), colorHash: tint.hash, weight: weight.rawValue)
        if let cached = symbolCache[key] { return cached }
        let image = art.painted(name, font: font, color: tint, weight: weight)
        if let image {
            if symbolCache.count > 256 { symbolCache.removeAll(keepingCapacity: true) }
            symbolCache[key] = image
        }
        return image
    }

    private func resolveColor(_ value: String) -> UIColor? {
        let basePart: Substring
        let alpha: CGFloat?
        if let slash = value.firstIndex(of: "/") {
            basePart = value[..<slash]
            if let pct = Double(value[value.index(after: slash)...]) {
                alpha = CGFloat(min(max(pct / 100.0, 0), 1))
            } else {
                alpha = nil
            }
        } else {
            basePart = value[...]
            alpha = nil
        }

        let name = String(basePart)
        let mapped = stylesheet.color(name, dark: dark)
        let baseColor = Self.hexColor(mapped) ?? Self.systemColor(mapped) ?? Self.hexColor(name) ?? Self.systemColor(name)
        guard let baseColor else { return nil }
        return alpha.map { baseColor.withAlphaComponent($0) } ?? baseColor
    }

    private static func hexColor(_ hex: String) -> UIColor? {
        guard hex.hasPrefix("#") else { return nil }
        var digits = String(hex.dropFirst())
        if digits.count == 3 { digits = digits.map { "\($0)\($0)" }.joined() }
        if digits.count == 6 { digits += "ff" }
        guard digits.count == 8, let value = UInt32(digits, radix: 16) else { return nil }
        return UIColor(
            red: CGFloat((value >> 24) & 0xFF) / 255,
            green: CGFloat((value >> 16) & 0xFF) / 255,
            blue: CGFloat((value >> 8) & 0xFF) / 255,
            alpha: CGFloat(value & 0xFF) / 255
        )
    }

    private static func systemColor(_ name: String) -> UIColor? {
        switch name {
        case "primary", "foreground": .label
        case "secondary", "muted-foreground": .secondaryLabel
        case "tertiary": .tertiaryLabel
        case "tint", "accent": .tintColor
        case "accent-foreground", "white": .white
        case "black": .black
        case "clear": .clear
        case "red", "danger": .systemRed
        case "orange", "warning": .systemOrange
        case "yellow": .systemYellow
        case "green", "success": .systemGreen
        case "mint": .systemMint
        case "teal": .systemTeal
        case "cyan": .systemCyan
        case "blue": .systemBlue
        case "indigo": .systemIndigo
        case "purple": .systemPurple
        case "pink": .systemPink
        case "brown": .systemBrown
        case "gray": .systemGray
        case "background": .systemBackground
        case "grouped", "sidebar": .systemGroupedBackground
        case "fill", "muted": .secondarySystemFill
        case "separator", "border": .separator
        case "secondaryGrouped", "card": .secondarySystemGroupedBackground
        case "list-hover": UIColor.tintColor.withAlphaComponent(0.08)
        case "list-active": UIColor.tintColor.withAlphaComponent(0.15)
        default: nil
        }
    }

    private static func uiTextStyle(_ name: String?) -> UIFont.TextStyle? {
        switch name {
        case "largeTitle": .largeTitle
        case "title": .title1
        case "title2": .title2
        case "title3": .title3
        case "headline": .headline
        case "subheadline": .subheadline
        case "body": .body
        case "callout": .callout
        case "footnote": .footnote
        case "caption": .caption1
        case "caption2": .caption2
        default: nil
        }
    }

    private static func uiWeight(_ name: String?) -> UIFont.Weight? {
        switch name {
        case "ultralight": .ultraLight
        case "thin": .thin
        case "light": .light
        case "regular", "normal": .regular
        case "medium": .medium
        case "semibold": .semibold
        case "bold": .bold
        case "heavy": .heavy
        case "black": .black
        default: nil
        }
    }

    private static func symbolWeight(_ name: String?) -> UIImage.SymbolWeight {
        switch name {
        case "ultralight": .ultraLight
        case "thin": .thin
        case "light": .light
        case "medium": .medium
        case "semibold": .semibold
        case "bold": .bold
        case "heavy": .heavy
        case "black": .black
        default: .regular
        }
    }

    private static func uiDesign(_ name: String?) -> UIFontDescriptor.SystemDesign? {
        switch name {
        case "monospaced", "mono": .monospaced
        case "rounded": .rounded
        case "serif": .serif
        default: nil
        }
    }

    private static func weighted(_ font: UIFont, _ weight: UIFont.Weight) -> UIFont {
        let descriptor = font.fontDescriptor.addingAttributes([.traits: [UIFontDescriptor.TraitKey.weight: weight]])
        return UIFont(descriptor: descriptor, size: font.pointSize)
    }

    private struct FontKey: Hashable {
        let size: Double?, font: String?, weight: String?, design: String?, digits: Bool
    }

    private struct SymbolKey: Hashable {
        let name: String, fontSize: CGFloat, colorHash: Int, weight: Int
    }

    private struct LayoutKey: Hashable {
        let digest: Int, width: CGFloat
    }
}

/// A compiled, flat draw list for a single MoonFrame `Node` row: measured once
/// per `(node.digest, width)` and drawn in one CoreGraphics pass with zero
/// nested subviews or Auto Layout.
@MainActor
final class MoonNodeLayout {
    enum DrawOp {
        case roundedRect(CGRect, UIColor, CGFloat, border: (UIColor, CGFloat)?)
        case image(CGRect, UIImage)
        case text(CGRect, NSAttributedString, Int, String)
    }

    let height: CGFloat
    let hasDisclosure: Bool
    let route: LuauValue?
    let contextNodes: [Node]
    let swipeNodes: [Node]
    let ops: [DrawOp]

    init(
        height: CGFloat, hasDisclosure: Bool,
        route: LuauValue?, contextNodes: [Node], swipeNodes: [Node], ops: [DrawOp]
    ) {
        self.height = height
        self.hasDisclosure = hasDisclosure
        self.route = route
        self.contextNodes = contextNodes
        self.swipeNodes = swipeNodes
        self.ops = ops
    }

    /// Whether `node` can be rendered purely via `MoonNodeCell` without falling
    /// back to SwiftUI `NodeView` hosting.
    static func canRenderNatively(_ node: Node) -> Bool {
        if node.props["rotate"] != nil { return false }
        if case .table(_, let style)? = node.props["style"], style["glass"] == .bool(true) { return false }
        switch node.kind {
        case .link, .column, .row, .spacer, .text, .icon, .label, .divider, .badge:
            return node.children.allSatisfy(canRenderNatively)
        default:
            return false
        }
    }

    static func compile(_ root: Node, width: CGFloat, style: MoonNodeStyle) -> MoonNodeLayout {
        var node = root
        var route: LuauValue?
        var hasDisclosure = false
        var contextNodes = root.elements("context")
        var swipeNodes = root.elements("swipe")

        if root.kind == .link {
            route = root.props["route"]
            hasDisclosure = true
            if let inner = root.children.first {
                node = inner
                if contextNodes.isEmpty { contextNodes = inner.elements("context") }
                if swipeNodes.isEmpty { swipeNodes = inner.elements("swipe") }
            }
        }

        let leading: CGFloat = 16
        let trailing: CGFloat = hasDisclosure ? 16 + (style.chevronImage?.size.width ?? 8) + 10 : 16
        let verticalPad: CGFloat = 10
        let contentWidth = max(width - leading - trailing, 40)

        var ops: [DrawOp] = []
        let measured = layoutNode(node, maxWidth: contentWidth, origin: CGPoint(x: leading, y: verticalPad), style: style, ops: &ops)
        let totalHeight = max(44, ceil(measured.height + verticalPad * 2))

        return MoonNodeLayout(
            height: totalHeight,
            hasDisclosure: hasDisclosure,
            route: route,
            contextNodes: contextNodes,
            swipeNodes: swipeNodes,
            ops: ops
        )
    }

    // MARK: - Single-pass flexbox layout over MoonKit.Node

    private struct BoxMetrics {
        let size: CGSize
        let ops: [DrawOp]
        let isSpacer: Bool
        let isFlexibleText: Bool
    }

    private static func layoutNode(
        _ node: Node,
        maxWidth: CGFloat,
        origin: CGPoint,
        style: MoonNodeStyle,
        ops: inout [DrawOp]
    ) -> CGSize {
        let built = measureAndEmit(node, maxWidth: maxWidth, style: style)
        appendShifted(built.ops, by: origin, to: &ops)
        return built.size
    }

    private static func measureAndEmit(_ node: Node, maxWidth: CGFloat, style: MoonNodeStyle) -> BoxMetrics {
        let rule = style.stylesheet.resolve(node)
        let pad = rule.padding.map {
            UIEdgeInsets(top: CGFloat($0.top), left: CGFloat($0.leading), bottom: CGFloat($0.bottom), right: CGFloat($0.trailing))
        } ?? .zero
        let fixedW = node.number("width").map { CGFloat($0) }
        let fixedH = node.number("height").map { CGFloat($0) }
        let outerMaxW = fixedW.map { min($0, maxWidth) } ?? maxWidth
        let innerMaxW = max(outerMaxW - pad.left - pad.right, 1)

        switch node.kind {
        case .spacer:
            return BoxMetrics(size: .zero, ops: [], isSpacer: true, isFlexibleText: false)

        case .divider:
            let h: CGFloat = 1 / max(style.traits.displayScale, 1)
            let color = style.color(rule.color) ?? UIColor.separator.resolvedColor(with: style.traits)
            return BoxMetrics(
                size: CGSize(width: outerMaxW, height: h),
                ops: [.roundedRect(CGRect(x: 0, y: 0, width: outerMaxW, height: h), color, 0, border: nil)],
                isSpacer: false, isFlexibleText: false
            )

        case .icon:
            let name = node.text ?? ""
            let img = style.symbol(name, rule: rule)
            let sz = img?.size ?? CGSize(width: 14, height: 14)
            let w = fixedW ?? (sz.width + pad.left + pad.right)
            let h = fixedH ?? (sz.height + pad.top + pad.bottom)
            var out: [DrawOp] = []
            emitBox(CGRect(x: 0, y: 0, width: w, height: h), rule: rule, style: style, to: &out)
            if let img {
                let ix = pad.left + floor((w - pad.left - pad.right - sz.width) / 2)
                let iy = pad.top + floor((h - pad.top - pad.bottom - sz.height) / 2)
                out.append(.image(CGRect(x: ix, y: iy, width: sz.width, height: sz.height), img))
            }
            return BoxMetrics(size: CGSize(width: w, height: h), ops: out, isSpacer: false, isFlexibleText: false)

        case .text, .badge:
            let text = node.text ?? ""
            let digits = node.flag("digits")
            let font = style.font(for: rule, digits: digits)
            let ink = style.color(rule.color) ?? UIColor.label.resolvedColor(with: style.traits)
            let lines = node.integer("lines", in: 1...20) ?? (node.kind == .badge ? 1 : 0)
            let para = lines == 1 ? style.singleLineParagraph : style.multiLineParagraph
            let attr = NSAttributedString(string: text, attributes: [.font: font, .foregroundColor: ink, .paragraphStyle: para])
            let natural = TextMeasure.size(attr, maxWidth: innerMaxW, lines: lines)
            let textW = min(ceil(natural.width), innerMaxW)
            let textH = max(ceil(font.lineHeight), ceil(natural.height))
            let w = fixedW ?? (textW + pad.left + pad.right)
            let h = fixedH ?? (textH + pad.top + pad.bottom)
            var out: [DrawOp] = []
            emitBox(CGRect(x: 0, y: 0, width: w, height: h), rule: rule, style: style, to: &out)
            let tx = pad.left + (fixedW != nil ? floor(max(0, w - pad.left - pad.right - textW) / 2) : 0)
            let ty = pad.top + (fixedH != nil ? floor(max(0, h - pad.top - pad.bottom - textH) / 2) : 0)
            out.append(.text(CGRect(x: tx, y: ty, width: min(textW, w - pad.left - pad.right), height: textH), attr, lines, text))
            // Plain text without a pill background can shrink horizontally inside rows.
            let flexible = fixedW == nil && rule.background == nil
            return BoxMetrics(size: CGSize(width: w, height: h), ops: out, isSpacer: false, isFlexibleText: flexible)

        case .label:
            let text = node.text ?? ""
            let iconName = node.string("icon")
            var items: [Node] = []
            var styleTable: [String: LuauValue] = [:]
            if case .table(_, let s)? = node.props["style"] { styleTable = s }
            if let iconName {
                items.append(Node(.fields(["type": .string("icon"), "name": .string(iconName), "style": .fields(styleTable)])))
            }
            items.append(Node(.fields(["type": .string("text"), "text": .string(text), "style": .fields(styleTable)])))
            return layoutRow(children: items, gap: 6, align: "center", pad: pad, fixedW: fixedW, fixedH: fixedH, maxWidth: outerMaxW, rule: rule, style: style)

        case .row:
            let gap = CGFloat(node.number("gap") ?? 8)
            let align = node.string("align") ?? "center"
            return layoutRow(children: node.children, gap: gap, align: align, pad: pad, fixedW: fixedW, fixedH: fixedH, maxWidth: outerMaxW, rule: rule, style: style)

        case .column, .link:
            let gap = CGFloat(node.number("gap") ?? 8)
            let align = node.string("align") ?? "leading"
            return layoutColumn(children: node.children, gap: gap, align: align, pad: pad, fixedW: fixedW, fixedH: fixedH, maxWidth: outerMaxW, rule: rule, style: style)

        default:
            return BoxMetrics(size: .zero, ops: [], isSpacer: false, isFlexibleText: false)
        }
    }

    private static func layoutColumn(
        children: [Node], gap: CGFloat, align: String, pad: UIEdgeInsets,
        fixedW: CGFloat?, fixedH: CGFloat?, maxWidth: CGFloat, rule: StyleRule, style: MoonNodeStyle
    ) -> BoxMetrics {
        let innerW = max((fixedW ?? maxWidth) - pad.left - pad.right, 1)
        var boxes: [BoxMetrics] = []
        boxes.reserveCapacity(children.count)
        var spacerCount = 0
        var usedH: CGFloat = 0
        var maxChildW: CGFloat = 0

        for child in children {
            let box = measureAndEmit(child, maxWidth: innerW, style: style)
            boxes.append(box)
            if box.isSpacer {
                spacerCount += 1
            } else {
                usedH += box.size.height
                if box.size.width > maxChildW { maxChildW = box.size.width }
            }
        }
        let nonEmptyCount = boxes.count
        let totalGaps = nonEmptyCount > 1 ? gap * CGFloat(nonEmptyCount - 1) : 0
        let contentW = fixedW.map { $0 - pad.left - pad.right } ?? max(maxChildW, innerW)
        let naturalH = usedH + totalGaps
        let contentH = fixedH.map { max(0, $0 - pad.top - pad.bottom) } ?? naturalH
        let extraH = max(0, contentH - naturalH)
        let spacerH = spacerCount > 0 ? extraH / CGFloat(spacerCount) : 0

        let boxW = fixedW ?? (contentW + pad.left + pad.right)
        let boxH = fixedH ?? (contentH + pad.top + pad.bottom)

        var out: [DrawOp] = []
        emitBox(CGRect(x: 0, y: 0, width: boxW, height: boxH), rule: rule, style: style, to: &out)

        var y = pad.top
        for (i, box) in boxes.enumerated() {
            if box.isSpacer {
                y += spacerH
            } else {
                let x: CGFloat = switch align {
                case "center": pad.left + floor((contentW - box.size.width) / 2)
                case "trailing", "right": pad.left + max(0, contentW - box.size.width)
                default: pad.left
                }
                appendShifted(box.ops, by: CGPoint(x: x, y: y), to: &out)
                y += box.size.height
            }
            if i + 1 < boxes.count { y += gap }
        }
        return BoxMetrics(size: CGSize(width: boxW, height: boxH), ops: out, isSpacer: false, isFlexibleText: false)
    }

    private static func layoutRow(
        children: [Node], gap: CGFloat, align: String, pad: UIEdgeInsets,
        fixedW: CGFloat?, fixedH: CGFloat?, maxWidth: CGFloat, rule: StyleRule, style: MoonNodeStyle
    ) -> BoxMetrics {
        let innerW = max((fixedW ?? maxWidth) - pad.left - pad.right, 1)
        var boxes: [BoxMetrics] = children.map { measureAndEmit($0, maxWidth: innerW, style: style) }
        let totalGaps = boxes.count > 1 ? gap * CGFloat(boxes.count - 1) : 0
        let spacerCount = boxes.filter(\.isSpacer).count
        let sumW = boxes.reduce(CGFloat(0)) { $0 + $1.size.width }

        // If children overflow innerW, shrink flexible text items proportionally (or clamp the widest).
        if sumW + totalGaps > innerW {
            var excess = (sumW + totalGaps) - innerW
            let flexIndices = boxes.indices.filter { boxes[$0].isFlexibleText }
                .sorted { boxes[$0].size.width > boxes[$1].size.width }
            for idx in flexIndices where excess > 0.5 {
                let cur = boxes[idx].size.width
                let target = max(24, cur - excess)
                let shrunk = measureAndEmit(children[idx], maxWidth: target, style: style)
                excess -= max(0, cur - shrunk.size.width)
                boxes[idx] = shrunk
            }
        }

        let finalUsedW = boxes.reduce(CGFloat(0)) { $0 + $1.size.width }
        let maxChildH = boxes.reduce(CGFloat(0)) { max($0, $1.size.height) }
        let hasSpacers = spacerCount > 0
        let contentW = fixedW.map { $0 - pad.left - pad.right } ?? (hasSpacers ? innerW : min(finalUsedW + totalGaps, innerW))
        let contentH = fixedH.map { max(0, $0 - pad.top - pad.bottom) } ?? maxChildH
        let spacerW = hasSpacers ? max(0, contentW - finalUsedW - totalGaps) / CGFloat(spacerCount) : 0

        let boxW = fixedW ?? (contentW + pad.left + pad.right)
        let boxH = fixedH ?? (contentH + pad.top + pad.bottom)

        var out: [DrawOp] = []
        emitBox(CGRect(x: 0, y: 0, width: boxW, height: boxH), rule: rule, style: style, to: &out)

        var x = pad.left
        for (i, box) in boxes.enumerated() {
            if box.isSpacer {
                x += spacerW
            } else {
                let y: CGFloat = switch align {
                case "top": pad.top
                case "bottom": pad.top + max(0, contentH - box.size.height)
                default: pad.top + floor((contentH - box.size.height) / 2)
                }
                appendShifted(box.ops, by: CGPoint(x: x, y: y), to: &out)
                x += box.size.width
            }
            if i + 1 < boxes.count { x += gap }
        }
        return BoxMetrics(size: CGSize(width: boxW, height: boxH), ops: out, isSpacer: false, isFlexibleText: false)
    }

    private static func emitBox(_ rect: CGRect, rule: StyleRule, style: MoonNodeStyle, to ops: inout [DrawOp]) {
        let bg = style.color(rule.background)
        let borderColor: UIColor? = if let edges = rule.edges, edges != "none" {
            style.color(rule.border ?? "border")
        } else {
            nil
        }
        guard bg != nil || borderColor != nil else { return }
        let rawRadius = CGFloat(rule.radius ?? 0)
        let radius = min(rawRadius, min(rect.width, rect.height) / 2)
        let border = borderColor.map { ($0, CGFloat(rule.borderWidth ?? 1)) }
        ops.append(.roundedRect(rect, bg ?? .clear, radius, border: border))
    }

    private static func appendShifted(_ ops: [DrawOp], by delta: CGPoint, to out: inout [DrawOp]) {
        guard delta.x != 0 || delta.y != 0 else {
            out.append(contentsOf: ops)
            return
        }
        for op in ops {
            switch op {
            case let .roundedRect(r, c, rad, border):
                out.append(.roundedRect(r.offsetBy(dx: delta.x, dy: delta.y), c, rad, border: border))
            case let .image(r, img):
                out.append(.image(r.offsetBy(dx: delta.x, dy: delta.y), img))
            case let .text(r, attr, lines, raw):
                out.append(.text(r.offsetBy(dx: delta.x, dy: delta.y), attr, lines, raw))
            }
        }
    }
}

/// Single-layer CoreGraphics canvas view for `MoonNodeCell` (Tweetie-style fast
/// scrolling: one `UIView`, zero nested subviews, lazy accessibility elements).
final class MoonNodeCanvasView: UIView {
    private var displayedLayout: MoonNodeLayout?
    private var ops: [MoonNodeLayout.DrawOp] { displayedLayout?.ops ?? [] }
    private var cachedA11y: [Any]?

    override init(frame: CGRect) {
        super.init(frame: frame)
        isOpaque = false
        backgroundColor = .clear
        contentMode = .redraw
    }

    @available(*, unavailable)
    required init?(coder: NSCoder) { fatalError("init(coder:) is not used") }

    func show(_ layout: MoonNodeLayout) {
        // The same node and width get a new compiled layout when the appearance changes.
        guard displayedLayout !== layout else { return }
        displayedLayout = layout
        cachedA11y = nil
        setNeedsDisplay()
    }

    override func draw(_ rect: CGRect) {
        for op in ops {
            switch op {
            case let .roundedRect(frame, fill, radius, border):
                let path = radius > 0
                    ? UIBezierPath(roundedRect: frame, cornerRadius: radius)
                    : UIBezierPath(rect: frame)
                if fill != .clear {
                    fill.setFill()
                    path.fill()
                }
                if let (stroke, width) = border {
                    stroke.setStroke()
                    path.lineWidth = width
                    path.stroke()
                }
            case let .image(frame, image):
                image.draw(in: frame)
            case let .text(frame, attr, lines, _):
                let options: NSStringDrawingOptions = lines == 1
                    ? [.usesLineFragmentOrigin, .truncatesLastVisibleLine]
                    : [.usesLineFragmentOrigin, .usesFontLeading, .truncatesLastVisibleLine]
                let drawRect = CGRect(x: frame.minX, y: frame.minY, width: ceil(frame.width) + 1, height: ceil(frame.height) + 2)
                attr.draw(with: drawRect, options: options, context: nil)
            }
        }
    }

    override var accessibilityElements: [Any]? {
        get {
            if let cachedA11y { return cachedA11y }
            var elements: [UIAccessibilityElement] = []
            for op in ops {
                if case let .text(frame, _, _, raw) = op, !raw.isEmpty {
                    let el = UIAccessibilityElement(accessibilityContainer: self)
                    el.accessibilityLabel = raw
                    el.accessibilityTraits = .staticText
                    el.accessibilityFrameInContainerSpace = frame
                    elements.append(el)
                }
            }
            cachedA11y = elements
            return elements
        }
        set { cachedA11y = newValue }
    }
}

/// Pure UIKit cell that renders any compiled `MoonNodeLayout` in a single pass.
final class MoonNodeCell: UITableViewCell {
    static let reuseID = "MoonNodeCell"

    private let canvas = MoonNodeCanvasView()
    private let chevronLayer = makeStaticLayer()
    private let separatorLayer = makeStaticLayer()
    private var hasDisclosure = false
    private var chevronSize: CGSize = .zero

    override init(style: UITableViewCell.CellStyle, reuseIdentifier: String?) {
        super.init(style: style, reuseIdentifier: reuseIdentifier)
        contentView.addSubview(canvas)
        contentView.layer.addSublayer(chevronLayer)
        contentView.layer.addSublayer(separatorLayer)
    }

    @available(*, unavailable)
    required init?(coder: NSCoder) { fatalError("init(coder:) is not used") }

    func show(_ layout: MoonNodeLayout, style: MoonNodeStyle, last: Bool) {
        canvas.show(layout)
        hasDisclosure = layout.hasDisclosure
        let scale = traitCollection.displayScale
        chevronLayer.contentsScale = scale
        separatorLayer.contentsScale = scale
        if hasDisclosure, let chev = style.chevronImage {
            chevronLayer.isHidden = false
            chevronLayer.contents = chev.cgImage
            chevronSize = chev.size
        } else {
            chevronLayer.isHidden = true
            chevronSize = .zero
        }
        separatorLayer.isHidden = last
        if !last {
            separatorLayer.backgroundColor = UIColor.separator.resolvedColor(with: traitCollection).cgColor
        }
        setNeedsLayout()
    }

    override func layoutSubviews() {
        super.layoutSubviews()
        let b = contentView.bounds
        canvas.frame = b
        CATransaction.begin()
        CATransaction.setDisableActions(true)
        if hasDisclosure, !chevronLayer.isHidden {
            chevronLayer.frame = CGRect(
                x: b.width - 16 - chevronSize.width,
                y: floor((b.height - chevronSize.height) / 2),
                width: chevronSize.width,
                height: chevronSize.height
            )
        }
        let hairline = 1 / max(traitCollection.displayScale, 1)
        separatorLayer.frame = CGRect(x: 16, y: b.height - hairline, width: max(b.width - 16, 0), height: hairline)
        CATransaction.commit()
    }
}

private extension TextMeasure {
    @MainActor
    static func size(_ attr: NSAttributedString, maxWidth: CGFloat, lines: Int) -> CGSize {
        guard attr.length > 0, maxWidth > 0 else { return .zero }
        if lines == 1 {
            let full = attr.size()
            return CGSize(width: min(ceil(full.width), maxWidth), height: ceil(full.height))
        }
        let full = attr.boundingRect(
            with: CGSize(width: maxWidth, height: .greatestFiniteMagnitude),
            options: [.usesLineFragmentOrigin, .usesFontLeading],
            context: nil
        )
        if lines == 0 {
            return CGSize(width: min(ceil(full.width), maxWidth), height: ceil(full.height))
        }
        let cappedH = TextMeasure.height(attr, width: maxWidth, lines: lines)
        let exactH = min(ceil(full.height), ceil(cappedH))
        return CGSize(width: min(ceil(full.width), maxWidth), height: exactH)
    }
}
