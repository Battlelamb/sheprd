import SheprdRemoteCore
import SheprdTerminal
import SwiftUI
import UIKit
import os

/// A terminal's monospaced font: one of the app's own, measured rather than
/// assumed, as every font's cell has its own proportions. A font that is
/// not in this build falls back to the system's.
struct TermFont: Hashable, Sendable {
    let choice: AppFont

    /// The fonts Settings offers.
    static let choices = AppFont.allCases.filter { font in
        font.isMonospace && (font.regularPostScriptName.map { UIFont(name: $0, size: 12) != nil } ?? true)
    }

    init(_ choice: AppFont = .mono) { self.choice = choice }

    /// The font at `size` points. Ligatures are off: a terminal's
    /// characters keep a cell each.
    func font(_ size: CGFloat, bold: Bool = false, italic: Bool = false) -> UIFont {
        let key = Key(font: self, size: size, bold: bold, italic: italic)
        return Self.made.withLockUnchecked { made in
            if let font = made[key] { return font }
            // A pinch passes through many sizes.
            if made.count >= 64 { made.removeAll(keepingCapacity: true) }
            let font = make(size, bold: bold, italic: italic)
            made[key] = font
            return font
        }
    }

    /// A cell's width and height for each point of font size.
    var ratio: CGSize {
        let font = font(100)
        return CGSize(width: ("M" as NSString).size(withAttributes: [.font: font]).width / 100, height: font.lineHeight / 100)
    }

    func lineHeight(_ size: CGFloat) -> CGFloat { font(size).lineHeight }

    /// The point size at which `columns` cells fill `width`, up to `most`.
    func fit(columns: Int, width: CGFloat, most: CGFloat = 14) -> CGFloat {
        guard columns > 0 else { return 11 }
        return max(4, min(most, width / (CGFloat(columns) * ratio.width)))
    }

    private struct Key: Hashable {
        let font: TermFont
        let size: CGFloat
        let bold, italic: Bool
    }

    // Fonts never change once made, so any thread may use them.
    private static let made = OSAllocatedUnfairLock(uncheckedState: [Key: UIFont]())

    private func make(_ size: CGFloat, bold: Bool, italic: Bool) -> UIFont {
        let upright = (bold ? choice.boldPostScriptName : choice.regularPostScriptName).flatMap { Self.bundled($0, size: size) }
            ?? .monospacedSystemFont(ofSize: size, weight: bold ? .bold : .regular)
        guard italic else { return upright }
        if let slanted = CTFontCreateCopyWithSymbolicTraits(upright, 0, nil, .traitItalic, .traitItalic) { return slanted as UIFont }
        // The bundled fonts have no italic of their own.
        return UIFont(descriptor: upright.fontDescriptor.withMatrix(CGAffineTransform(a: 1, b: 0, c: 0.2, d: 1, tx: 0, ty: 0)), size: size)
    }

    private static func bundled(_ name: String, size: CGFloat) -> UIFont? {
        UIFont(name: name, size: size).map { font in
            let off = [(kLigaturesType, kCommonLigaturesOffSelector), (kContextualAlternatesType, kContextualAlternatesOffSelector)]
            return UIFont(descriptor: font.fontDescriptor.addingAttributes([
                .featureSettings: off.map { [UIFontDescriptor.FeatureKey.type: $0, .selector: $1] },
            ]), size: size)
        }
    }
}

/// How terminals are drawn: the theme and the font picked in Settings.
struct TermLook: Equatable {
    var theme = TermTheme.named(nil)
    var font = TermFont()
}

/// The terminals' theme, font, and text size, kept on this phone for every
/// terminal and both renderers.
@MainActor
@Observable
final class TermLookStore {
    static let themeKey = "terminalTheme", fontKey = "terminalFont", sizeKey = "terminalTextSize"

    private(set) var look: TermLook
    /// The text size, in whole points, a terminal held at the phone's size
    /// is sized for.
    var points: Int {
        didSet { if points != oldValue { defaults.set(points, forKey: Self.sizeKey) } }
    }

    @ObservationIgnored private let defaults: UserDefaults

    var theme: TermTheme {
        get { look.theme }
        set {
            look.theme = newValue
            defaults.set(newValue.id, forKey: Self.themeKey)
        }
    }

    var font: AppFont {
        get { look.font.choice }
        set {
            look.font = TermFont(newValue)
            defaults.set(newValue.rawValue, forKey: Self.fontKey)
        }
    }

    init(defaults: UserDefaults = .standard) {
        self.defaults = defaults
        let font = defaults.string(forKey: Self.fontKey).flatMap(AppFont.init).flatMap { TermFont.choices.contains($0) ? $0 : nil }
        look = TermLook(theme: .named(defaults.string(forKey: Self.themeKey)), font: TermFont(font ?? .mono))
        points = TermTextSize.saved(defaults.object(forKey: Self.sizeKey) as? Int)
    }
}
