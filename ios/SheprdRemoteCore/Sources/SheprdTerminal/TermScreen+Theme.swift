import SheprdRemoteCore

extension TermRGB {
    /// A theme's color, 0xRRGGBB.
    public init(hex: UInt32) {
        self.init(UInt8((hex >> 16) & 0xFF), UInt8((hex >> 8) & 0xFF), UInt8(hex & 0xFF))
    }
}

extension TermTheme {
    private static let names = ["black", "red", "green", "yellow", "blue", "magenta", "cyan", "white"]
    private static let indices = Dictionary(uniqueKeysWithValues: names.enumerated().flatMap {
        [($1, $0), ("bright_" + $1, $0 + 8)]
    })

    /// The color a screen names: one of the theme's for an ANSI name, or
    /// the program's own `#rrggbb`. Nil for anything else.
    public func color(_ name: String) -> UInt32? {
        if let index = Self.indices[name] { return palette.indices.contains(index) ? palette[index] : nil }
        guard name.hasPrefix("#"), name.count == 7 else { return nil }
        return UInt32(name.dropFirst(), radix: 16)
    }

    static func name(_ color: UInt32) -> String {
        let hex = String(color & 0xFFFFFF, radix: 16)
        return "#" + String(repeating: "0", count: 6 - hex.count) + hex
    }

    /// `row` with the cells at `columns` in the theme's selection colors,
    /// for a theme that has them; the text keeps its cells.
    public func selecting(_ columns: ClosedRange<Int>, in row: [TermScreen.Run]) -> [TermScreen.Run] {
        guard let selection else { return row }
        var out: [TermScreen.Run] = []
        var column = 0
        for run in row {
            var part = run
            part.text = ""
            var partSelected = false
            for character in run.text {
                let selected = columns.contains(column)
                if selected != partSelected {
                    if !part.text.isEmpty { out.append(part) }
                    part = run
                    part.text = ""
                    partSelected = selected
                    if selected {
                        // Over an inverse cell too, whose colors swap.
                        let ink = selectionText.map(Self.name) ?? (run.inverse ? run.bg ?? Self.name(background) : run.fg)
                        part.inverse = false
                        part.fg = ink
                        part.bg = Self.name(selection)
                    }
                }
                part.text.append(character)
                column += TermScreen.cells(String(character))
            }
            if !part.text.isEmpty { out.append(part) }
        }
        return out
    }
}
