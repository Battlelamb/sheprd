import CoreGraphics
import Foundation
import SheprdRemoteCore
@testable import SheprdTerminal
import Testing

/// The text size and the theme.
struct TermLookTests {
    @Test func aPinchFollowsTheFingersAndSnapsToWholePoints() {
        var pinch = TermPinch(base: 12)
        #expect(did(!pinch.pinch(1.04)))
        #expect(pinch.points == 12 && abs(pinch.live - 12.48) < 0.001)
        #expect(did(pinch.pinch(1.05)))
        #expect(pinch.points == 13)
        #expect(did(!pinch.pinch(1.06)))
        #expect(did(pinch.pinch(100) && pinch.points == 24 && pinch.live == 24))
        #expect(did(!pinch.pinch(200)))
        #expect(did(pinch.pinch(0.01) && pinch.points == 6 && pinch.live == 6))
        #expect(did(!pinch.pinch(.nan) && !pinch.pinch(0) && pinch.points == 6))
    }

    @Test func aSizeTooLargeForTheRoomStepsDown() {
        #expect(TermPinch.fitting(20) { $0 <= 17 } == 17)
        #expect(TermPinch.fitting(10) { _ in true } == 10)
        #expect(TermPinch.fitting(10) { _ in false } == 10)
    }

    @Test func savedSizesAreCheckedAndUnknownThemesFallBack() {
        #expect(TermTextSize.saved(nil) == 12 && TermTextSize.saved(5) == 12 && TermTextSize.saved(25) == 12)
        #expect(TermTextSize.saved(6) == 6 && TermTextSize.saved(24) == 24)
        #expect(TermTheme.named("gone").id == "sheprd-dark" && TermTheme.named(nil).id == "sheprd-dark")
        #expect(TermTheme.named("github-light-default").light)
    }

    @Test func namesTakeTheThemesColorsAndHexStaysTheProgramsOwn() {
        for theme in TermTheme.all {
            #expect(theme.palette.count == 16)
            #expect(theme.color("black") == theme.palette[0] && theme.color("white") == theme.palette[7])
            #expect(theme.color("bright_black") == theme.palette[8] && theme.color("bright_white") == theme.palette[15])
            #expect(theme.color("#00ff7F") == 0x00FF7F)
            #expect(theme.color("#12345") == nil && theme.color("mauve") == nil)
        }
    }

    private func row(_ json: String) throws -> [TermScreen.Run] {
        try JSONDecoder().decode([TermScreen.Run].self, from: Data(json.utf8))
    }

    @Test func aSelectionTakesTheThemesColorsCellByCell() throws {
        let theme = TermTheme.named("gruvbox-dark")
        let selection = try #require(theme.selection), ink = try #require(theme.selectionText)
        // 中 covers columns 2 and 3.
        let row = try row(#"[{"text":"ab中c","fg":"red","bold":true},{"text":"de","inverse":true}]"#)
        let selected = theme.selecting(1...5, in: row)
        #expect(selected.map(\.text) == ["a", "b中c", "d", "e"])
        #expect(selected.map(\.bg) == [nil, TermTheme.name(selection), TermTheme.name(selection), nil])
        #expect(selected[1].fg == TermTheme.name(ink) && selected[1].bold)
        #expect(!selected[2].inverse && selected[3].inverse && selected[0].fg == "red")
        // The app's tint is drawn over the text instead.
        #expect(TermTheme.named("sheprd-dark").selecting(1...5, in: row) == row)
    }

    #if canImport(GhosttyVt)
    @Test func theEmulatorTakesTheThemeAndKeepsWhatAProgramSet() throws {
        let emulator = try TermEmulator(columns: 10, rows: 2)
        let light = TermTheme.named("github-light-default"), dark = TermTheme.named("gruvbox-dark")
        emulator.setTheme(light)
        emulator.write(Data("\u{1B}[31mr\u{1B}[38;2;1;2;3mx\u{1B}[38;5;200mp".utf8))
        func colors() throws -> (TermFrame, [TermRGB?]) {
            let frame = try #require(emulator.frame(force: true))
            return (frame, try #require(frame.changed[0]).cells.prefix(3).map(\.foreground))
        }
        var (frame, inks) = try colors()
        #expect(frame.background == TermRGB(hex: light.background) && frame.foreground == TermRGB(hex: light.foreground))
        #expect(frame.cursor.color == TermRGB(hex: light.cursor))
        #expect(inks[0] == TermRGB(hex: light.palette[1]) && inks[1] == TermRGB(1, 2, 3))
        let indexed = inks[2]
        // At once in what is already on the screen.
        emulator.setTheme(dark)
        #expect(did(emulator.frame() != nil))
        (frame, inks) = try colors()
        #expect(frame.background == TermRGB(hex: dark.background))
        #expect(inks[0] == TermRGB(hex: dark.palette[1]) && inks[1] == TermRGB(1, 2, 3) && inks[2] == indexed)
        // OSC 11 wins over a later theme; OSC 111 gives it back.
        emulator.write(Data("\u{1B}]11;#102030\u{1B}\\".utf8))
        emulator.setTheme(light)
        #expect(try colors().0.background == TermRGB(0x10, 0x20, 0x30))
        emulator.write(Data("\u{1B}]111\u{1B}\\".utf8))
        #expect(try colors().0.background == TermRGB(hex: light.background))
    }
    #endif
}

/// A check of a call that changes what it is called on, which `#expect`
/// cannot take apart.
func did(_ result: Bool) -> Bool { result }
