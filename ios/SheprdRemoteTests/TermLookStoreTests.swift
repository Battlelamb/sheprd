import SheprdRemoteCore
import SheprdTerminal
import SwiftUI
import XCTest
@testable import SheprdRemote

/// The terminals' theme, font, and text size as the app keeps and draws
/// them, and what a pinch does to the size.
@MainActor
final class TermLookStoreTests: XCTestCase {
    private var suite = ""
    private var defaults: UserDefaults!

    override func setUp() async throws {
        suite = "term-look-\(UUID().uuidString)"
        defaults = try XCTUnwrap(UserDefaults(suiteName: suite))
    }

    override func tearDown() async throws { defaults.removePersistentDomain(forName: suite) }

    func testStartsAtTheDefaultsAndKeepsWhatIsPicked() {
        let store = TermLookStore(defaults: defaults)
        XCTAssertEqual(store.theme, .named(nil))
        XCTAssertEqual(store.font, .mono)
        XCTAssertEqual(store.points, 12)

        store.theme = .named("github-light-default")
        store.font = .firaCode
        store.points = 17
        let again = TermLookStore(defaults: defaults)
        XCTAssertEqual(again.theme.id, "github-light-default")
        XCTAssertEqual(again.font, .firaCode)
        XCTAssertEqual(again.points, 17)
    }

    func testWhatThisVersionDoesNotKnowFallsBack() {
        defaults.set("a-theme-from-later", forKey: TermLookStore.themeKey)
        defaults.set("a-font-from-later", forKey: TermLookStore.fontKey)
        defaults.set(90, forKey: TermLookStore.sizeKey)
        let store = TermLookStore(defaults: defaults)
        XCTAssertEqual(store.look, TermLook())
        XCTAssertEqual(store.points, 12)

        // A font of the app that is no terminal's.
        let proportional = AppFont.allCases.first { !$0.isMonospace }
        defaults.set(proportional?.rawValue, forKey: TermLookStore.fontKey)
        XCTAssertEqual(TermLookStore(defaults: defaults).font, .mono)
    }

    func testEveryFontOfferedKeepsOneCellWidth() {
        XCTAssertEqual(TermFont.choices.first, .mono)
        XCTAssertGreaterThan(TermFont.choices.count, 1, "the bundled fonts are missing")
        for choice in TermFont.choices {
            let font = TermFont(choice)
            for (bold, italic) in [(false, false), (true, false), (false, true), (true, true)] {
                let face = font.font(100, bold: bold, italic: italic)
                for text in ["M", "i", "0", " "] {
                    let width = (text as NSString).size(withAttributes: [.font: face]).width
                    XCTAssertEqual(width / 100, font.ratio.width, accuracy: 0.001, "\(choice) \(bold) \(italic) \(text)")
                }
                // A ligature would join these into fewer cells.
                let arrow = ("!==" as NSString).size(withAttributes: [.font: face]).width
                XCTAssertEqual(arrow / 100, 3 * font.ratio.width, accuracy: 0.003, "\(choice)")
            }
            // Text sized to fit the columns does.
            let size = font.fit(columns: 80, width: 361)
            XCTAssertLessThanOrEqual(80 * font.ratio.width * size, 361.001, "\(choice)")
        }
    }

    /// The app sets a font design on its windows, which would swap a
    /// bundled font for the system's proportional one.
    func testTheAppsFontDesignLeavesTheTerminalsFontAlone() throws {
        let row = try JSONDecoder().decode([TermScreen.Run].self, from: Data(#"[{"text":"iiWW fi 42"}]"#.utf8))
        func image(_ view: some View) -> Data? { ImageRenderer(content: view.frame(width: 200, height: 30)).uiImage?.pngData() }
        for choice in TermFont.choices {
            let look = TermLook(font: TermFont(choice))
            let plain = try XCTUnwrap(image(look.cells(row, size: 18)))
            XCTAssertEqual(image(look.cells(row, size: 18).fontDesign(.default)), plain, "\(choice)")
            XCTAssertEqual(image(look.cells(row, size: 18).fontDesign(.serif)), plain, "\(choice)")
            let card = try XCTUnwrap(image(TermThemeCard(theme: look.theme, font: look.font)))
            XCTAssertNotEqual(card, image(Color.clear))
        }
    }

    // MARK: Pinch

    /// A phone's room: fewer cells as the text grows, none past 20 points.
    private func room(_ points: Int) -> TermSize? {
        points > 20 ? nil : TermSize(cols: 600 / points, rows: 480 / points)
    }

    func testAPinchKeepsItsSizeAndIsShownUntilTheTerminalTakesIt() {
        let store = TermLookStore(defaults: defaults), sizing = TermSizing()
        XCTAssertNil(sizing.scale(for: 50))
        sizing.follow(1.25, columns: 50, look: store, fitting: room)
        XCTAssertEqual(try XCTUnwrap(sizing.scale(for: 50)), 1.25, accuracy: 0.001)
        XCTAssertEqual(sizing.reading, .init(size: TermSize(cols: 40, rows: 32), points: 15))
        XCTAssertEqual(store.points, 12, "nothing is kept until the fingers lift")

        sizing.finish(look: store, fitting: room)
        XCTAssertEqual(store.points, 15)
        XCTAssertEqual(sizing.asked, 15)
        XCTAssertNotNil(sizing.reading, "the pill lingers")
        XCTAssertEqual(try XCTUnwrap(sizing.scale(for: 50)), 1.25, accuracy: 0.001)
        XCTAssertNil(sizing.scale(for: 40), "the terminal's own size fits")
    }

    func testAgainRightAfterTheTerminalTookTheSizeStartsFromIt() throws {
        let store = TermLookStore(defaults: defaults), sizing = TermSizing()
        sizing.follow(1.25, columns: 50, look: store, fitting: room)
        sizing.finish(look: store, fitting: room)
        XCTAssertEqual(sizing.asked, 15)
        // Its answer is on screen, 40 columns wide, before the wait is over.
        sizing.follow(1, columns: 40, look: store, fitting: room)
        XCTAssertEqual(try XCTUnwrap(sizing.scale(for: 40)), 1, accuracy: 0.001)
        sizing.finish(look: store, fitting: room)

        store.points = 12
        sizing.follow(1.25, columns: 50, look: store, fitting: room)
        sizing.finish(look: store, fitting: room)
        sizing.reset(columns: 40, look: store, fitting: room)
        XCTAssertEqual(try XCTUnwrap(sizing.scale(for: 40)), 0.8, accuracy: 0.001)
    }

    func testAgainBeforeTheTerminalTookTheSizeKeepsTheTextWhereItIs() throws {
        let store = TermLookStore(defaults: defaults), sizing = TermSizing()
        sizing.follow(1.25, columns: 50, look: store, fitting: room)
        sizing.finish(look: store, fitting: room)
        sizing.follow(1, columns: 50, look: store, fitting: room)
        XCTAssertEqual(try XCTUnwrap(sizing.scale(for: 50)), 1.25, accuracy: 0.001)
    }

    func testAPinchPastWhatFitsKeepsTheLargestThatDoes() {
        let store = TermLookStore(defaults: defaults), sizing = TermSizing()
        sizing.follow(2, columns: 50, look: store, fitting: room)
        XCTAssertEqual(sizing.reading?.points, 20)
        sizing.finish(look: store, fitting: room)
        XCTAssertEqual(store.points, 20)
    }

    func testADoubleTapReturnsToTheDefault() {
        let store = TermLookStore(defaults: defaults), sizing = TermSizing()
        store.points = 15
        sizing.reset(columns: 40, look: store, fitting: room)
        XCTAssertEqual(store.points, 12)
        XCTAssertEqual(try XCTUnwrap(sizing.scale(for: 40)), 0.8, accuracy: 0.001)
    }

    func testATerminalThatNeverTakesTheSizeShowsItsOwnAgain() async throws {
        let store = TermLookStore(defaults: defaults), sizing = TermSizing()
        sizing.follow(1.25, columns: 50, look: store, fitting: room)
        sizing.finish(look: store, fitting: room)
        try await Task.sleep(for: TermSizing.patience + .milliseconds(500))
        XCTAssertNil(sizing.asked)
        XCTAssertNil(sizing.reading)
        XCTAssertNil(sizing.scale(for: 50))
    }
}
