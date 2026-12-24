import SheprdRemoteCore
import SwiftUI
import UIKit

/// Shared fonts, bitmaps, and cached `NSAttributedString` rendering for
/// `ChatTableController`. Inline Markdown parsing and text measurement are
/// cached per `(content, width, traitCollection)` so scrolling does zero
/// Markdown parsing and zero off-screen layout.
@MainActor
final class ChatRowStyle {
    let traits: UITraitCollection
    let art: HomeRowArt
    let bodyFont: UIFont
    let subheadlineFont: UIFont
    let subheadlineSemi: UIFont
    let footnoteFont: UIFont
    let captionFont: UIFont
    let captionMonoFont: UIFont
    let codeFont: UIFont
    let promptFont: UIFont
    let thoughtFont: UIFont

    let codeCardImage: UIImage
    let chevronRight: UIImage?
    let chevronDown: UIImage?
    let stepsIcon: UIImage?
    let filesIcon: UIImage?
    let photoIcon: UIImage?
    let waveformIcon: UIImage?

    private var markdownCache: [TextCacheKey: NSAttributedString] = [:]
    private var plainSizedCache: [TextCacheKey: NSAttributedString] = [:]
    private var listCache: [ListCacheKey: NSAttributedString] = [:]
    private var codeMeasureCache: [String: (height: CGFloat, maxWidth: CGFloat)] = [:]
    private let measurer: UILabel = {
        let label = UILabel()
        label.numberOfLines = 0
        label.lineBreakMode = .byWordWrapping
        return label
    }()

    init(traits: UITraitCollection) {
        self.traits = traits
        art = HomeRowArt(traits: traits)
        bodyFont = .preferredFont(forTextStyle: .body, compatibleWith: traits)
        let sub = UIFont.preferredFont(forTextStyle: .subheadline, compatibleWith: traits)
        subheadlineFont = sub
        subheadlineSemi = Self.weighted(sub, .semibold)
        let foot = UIFont.preferredFont(forTextStyle: .footnote, compatibleWith: traits)
        footnoteFont = foot
        let cap = UIFont.preferredFont(forTextStyle: .caption1, compatibleWith: traits)
        captionFont = cap
        captionMonoFont = .monospacedSystemFont(ofSize: cap.pointSize, weight: .regular)
        codeFont = .monospacedSystemFont(ofSize: foot.pointSize, weight: .regular)
        promptFont = Self.weighted(.preferredFont(forTextStyle: .title3, compatibleWith: traits), .semibold)
        let callout = UIFont.preferredFont(forTextStyle: .callout, compatibleWith: traits)
        thoughtFont = Self.italicized(callout)

        chevronRight = art.painted("chevron.right", font: cap, color: .tertiaryLabel, weight: .semibold)
        chevronDown = art.painted("chevron.down", font: cap, color: .tertiaryLabel, weight: .semibold)
        stepsIcon = art.painted("list.bullet.indent", font: sub, color: .secondaryLabel)
        filesIcon = art.painted("doc.on.doc", font: sub, color: .secondaryLabel)
        photoIcon = art.painted("photo", font: sub, color: .secondaryLabel)
        waveformIcon = art.painted("waveform", font: cap, color: .secondaryLabel)
        codeCardImage = Self.makeRoundedCard(radius: 12, traits: traits)
    }

    func headingStyle(_ level: Int) -> (textStyle: UIFont.TextStyle, weight: UIFont.Weight, topPadding: CGFloat) {
        switch level {
        case 1: (.title2, .bold, 6)
        case 2: (.title3, .semibold, 6)
        case 3: (.headline, .semibold, 2)
        default: (.subheadline, .semibold, 2)
        }
    }

    /// Cached `NSAttributedString` from inline Markdown (`:big[…]`, bold, italic, code, links).
    func attributedMarkdown(
        _ text: String,
        textStyle: UIFont.TextStyle = .body,
        weight: UIFont.Weight = .regular,
        color: UIColor = .label
    ) -> NSAttributedString {
        let key = TextCacheKey(text: text, style: textStyle.rawValue, weight: weight.rawValue, colorHash: color.hash)
        if let cached = markdownCache[key] { return cached }
        let parsed = InlineMarkdown.attributed(text)
        let result = convert(parsed, textStyle: textStyle, baseWeight: weight, color: color)
        if markdownCache.count > 600 { markdownCache.removeAll(keepingCapacity: true) }
        markdownCache[key] = result
        return result
    }

    /// Cached `NSAttributedString` from user text with `:big[…]` size spans.
    func attributedPlainSized(
        _ text: String,
        textStyle: UIFont.TextStyle = .title3,
        weight: UIFont.Weight = .semibold,
        color: UIColor = .label
    ) -> NSAttributedString {
        let key = TextCacheKey(text: text, style: textStyle.rawValue, weight: weight.rawValue, colorHash: color.hash)
        if let cached = plainSizedCache[key] { return cached }
        let parsed = InlineMarkdown.plainSized(text)
        let result = convert(parsed, textStyle: textStyle, baseWeight: weight, color: color)
        if plainSizedCache.count > 300 { plainSizedCache.removeAll(keepingCapacity: true) }
        plainSizedCache[key] = result
        return result
    }

    /// Cached `NSAttributedString` for an entire Markdown list with hanging indents.
    func attributedList(ordered: Bool, start: Int, items: [MarkdownListItem]) -> NSAttributedString {
        let key = ListCacheKey(ordered: ordered, start: start, items: items)
        if let cached = listCache[key] { return cached }
        let out = NSMutableAttributedString()
        let secondary = UIColor.secondaryLabel
        let numberFont = UIFont.monospacedDigitSystemFont(ofSize: bodyFont.pointSize, weight: .regular)
        for (index, item) in items.enumerated() {
            if index > 0 { out.append(NSAttributedString(string: "\n")) }
            let indent = CGFloat(item.depth) * 18
            let markerWidth: CGFloat = ordered ? 26 : 18
            let para = NSMutableParagraphStyle()
            para.firstLineHeadIndent = indent
            para.headIndent = indent + markerWidth
            para.tabStops = [NSTextTab(textAlignment: .left, location: indent + markerWidth)]
            para.paragraphSpacing = 4

            let markerStr: NSAttributedString
            if let checked = item.checked {
                let sym = checked ? "checkmark.square.fill" : "square"
                let tint = checked ? UIColor.tintColor : secondary
                if let img = art.painted(sym, font: bodyFont, color: tint) {
                    let attach = NSTextAttachment()
                    attach.image = img
                    let yOff = (bodyFont.capHeight - img.size.height) / 2
                    attach.bounds = CGRect(x: 0, y: yOff, width: img.size.width, height: img.size.height)
                    let m = NSMutableAttributedString(attachment: attach)
                    m.append(NSAttributedString(string: "\t", attributes: [.font: bodyFont]))
                    markerStr = m
                } else {
                    markerStr = NSAttributedString(string: checked ? "☑\t" : "☐\t", attributes: [.font: bodyFont, .foregroundColor: tint])
                }
            } else if ordered {
                markerStr = NSAttributedString(string: "\(start + index).\t", attributes: [.font: numberFont, .foregroundColor: secondary])
            } else {
                let bullet = item.depth == 0 ? "•\t" : "◦\t"
                markerStr = NSAttributedString(string: bullet, attributes: [.font: bodyFont, .foregroundColor: secondary])
            }

            let line = NSMutableAttributedString(attributedString: markerStr)
            line.append(attributedMarkdown(item.text))
            line.addAttribute(.paragraphStyle, value: para, range: NSRange(location: 0, length: line.length))
            out.append(line)
        }
        if listCache.count > 200 { listCache.removeAll(keepingCapacity: true) }
        listCache[key] = out
        return out
    }

    /// Exact height of `attributed` in a `UITextView` of width `width`.
    func measureTextView(_ attributed: NSAttributedString, width: CGFloat) -> CGFloat {
        guard width > 0, attributed.length > 0 else { return 0 }
        measurer.attributedText = attributed
        let size = measurer.sizeThatFits(CGSize(width: width, height: .greatestFiniteMagnitude))
        return ceil(size.height)
    }

    /// Exact height of a monospaced code block's text lines (cached per style).
    func measureCode(_ text: String) -> (height: CGFloat, maxWidth: CGFloat) {
        if let cached = codeMeasureCache[text] { return cached }
        let lines = text.split(separator: "\n", omittingEmptySubsequences: false)
        let lineH = ceil(codeFont.lineHeight)
        let height = max(lineH, CGFloat(lines.count) * lineH + 4)
        var maxW: CGFloat = 0
        let attrs: [NSAttributedString.Key: Any] = [.font: codeFont]
        for line in lines {
            let w = (String(line) as NSString).size(withAttributes: attrs).width
            if w > maxW { maxW = w }
        }
        let result = (ceil(height), ceil(maxW))
        if codeMeasureCache.count > 200 { codeMeasureCache.removeAll(keepingCapacity: true) }
        codeMeasureCache[text] = result
        return result
    }

    private func convert(
        _ styled: AttributedString,
        textStyle: UIFont.TextStyle,
        baseWeight: UIFont.Weight,
        color: UIColor
    ) -> NSAttributedString {
        let baseFont = UIFont.preferredFont(forTextStyle: textStyle, compatibleWith: traits)
        let baseSize = baseFont.pointSize
        // Cached runs can outlive a theme switch. Let the displaying label resolve their colors.
        let out = NSMutableAttributedString()

        for run in styled.runs {
            let fragment = String(styled[run.range].characters)
            let intent = run.inlinePresentationIntent ?? []
            let textSize = run[TextSizeAttribute.self]
            let isCode = intent.contains(.code)
            let isBold = (textSize?.heavy ?? false) || intent.contains(.stronglyEmphasized) || baseWeight.rawValue >= UIFont.Weight.semibold.rawValue
            let isItalic = intent.contains(.emphasized)
            let size = baseSize * CGFloat(textSize?.scale ?? 1.0)

            var font: UIFont
            if isCode {
                font = .monospacedSystemFont(ofSize: size * 0.92, weight: isBold ? .semibold : .regular)
            } else {
                let weight: UIFont.Weight = if let textSize, textSize.heavy {
                    .bold
                } else if intent.contains(.stronglyEmphasized) {
                    .bold
                } else {
                    baseWeight
                }
                font = .systemFont(ofSize: size, weight: weight)
            }
            if isItalic {
                font = Self.italicized(font)
            }

            var attrs: [NSAttributedString.Key: Any] = [
                .font: font,
                .foregroundColor: color,
            ]
            if intent.contains(.strikethrough) {
                attrs[.strikethroughStyle] = NSUnderlineStyle.single.rawValue
            }
            if let link = run.link {
                attrs[.link] = link
                attrs[.foregroundColor] = UIColor.tintColor
            }
            out.append(NSAttributedString(string: fragment, attributes: attrs))
        }
        return out
    }

    private static func makeRoundedCard(radius: CGFloat, traits: UITraitCollection) -> UIImage {
        let side = radius * 2 + 2
        let fill = UIColor.quaternarySystemFill.resolvedColor(with: traits)
        let format = UIGraphicsImageRendererFormat(for: traits)
        format.opaque = false
        let image = UIGraphicsImageRenderer(size: CGSize(width: side, height: side), format: format).image { _ in
            fill.setFill()
            UIBezierPath(roundedRect: CGRect(x: 0, y: 0, width: side, height: side), cornerRadius: radius).fill()
        }
        return image.resizableImage(withCapInsets: UIEdgeInsets(top: radius, left: radius, bottom: radius, right: radius))
    }

    private static func weighted(_ font: UIFont, _ weight: UIFont.Weight) -> UIFont {
        let descriptor = font.fontDescriptor.addingAttributes([.traits: [UIFontDescriptor.TraitKey.weight: weight]])
        return UIFont(descriptor: descriptor, size: font.pointSize)
    }

    private static func italicized(_ font: UIFont) -> UIFont {
        let traits = font.fontDescriptor.symbolicTraits.union(.traitItalic)
        guard let descriptor = font.fontDescriptor.withSymbolicTraits(traits) else { return font }
        return UIFont(descriptor: descriptor, size: font.pointSize)
    }

    private struct TextCacheKey: Hashable {
        let text: String
        let style: String
        let weight: CGFloat
        let colorHash: Int
    }

    private struct ListCacheKey: Hashable {
        let ordered: Bool
        let start: Int
        let items: [MarkdownListItem]
    }
}
