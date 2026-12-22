import Foundation

extension TermGridRow {
    /// The row as VoiceOver reads it, nil when there is nothing to read.
    /// Hidden text (SGR 8) is left out, as the screen does not show it
    /// either. So are box drawing, block elements, and icon fonts' private
    /// characters, which would be read out one by one.
    public var spoken: String? {
        var text = ""
        for cell in cells where cell.width != .spacerTail && cell.width != .spacerHead {
            let silent = !cell.hasText || cell.style.contains(.invisible) || Self.drawing(cell.scalar)
            text += silent ? " " : cell.text
        }
        let trimmed = text.trimmingCharacters(in: .whitespacesAndNewlines)
        return trimmed.isEmpty ? nil : trimmed
    }

    private static func drawing(_ scalar: UInt32) -> Bool {
        switch scalar {
        case 0x2500...0x259F, 0xE000...0xF8FF, 0xF0000...0x10FFFF: true
        default: false
        }
    }
}
