import UIKit
import XCTest

/// The terminal's key row under real touches: a quick second tap reaches
/// the key at all, which a SwiftUI button would drop.
final class TerminalKeysTests: XCTestCase {
    @MainActor
    func testDoubleTapLocksControlUntilTappedAgain() throws {
        try XCTSkipUnless(UIDevice.current.userInterfaceIdiom == .phone, "Exercises the iPhone key row.")
        continueAfterFailure = false
        let app = XCUIApplication()
        app.launchArguments = ["-demo", "YES", "-hideDemoBar", "YES", "-openTerm", "p3", "-AppleLanguages", "(en)"]
        app.launch()

        let control = app.buttons["ctrl"].firstMatch
        XCTAssertTrue(control.waitForExistence(timeout: 15))
        control.tap()
        XCTAssertTrue(control.wait(for: \.isSelected, toEqual: true, timeout: 3))
        XCTAssertNotEqual(control.value as? String, "Locked")
        control.tap()
        XCTAssertTrue(control.wait(for: \.isSelected, toEqual: false, timeout: 3))

        control.doubleTap()
        XCTAssertTrue(control.wait(for: \.isSelected, toEqual: true, timeout: 3))
        XCTAssertEqual(control.value as? String, "Locked")
        control.tap()
        XCTAssertTrue(control.wait(for: \.isSelected, toEqual: false, timeout: 3))
    }
}
