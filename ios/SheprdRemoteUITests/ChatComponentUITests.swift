import XCTest

/// A Luau component an agent shows in a chat: its controls work, and what
/// it sends waits in the message box.
final class ChatComponentUITests: XCTestCase {
    @MainActor
    func testAResultWaitsInTheMessageBox() {
        continueAfterFailure = false
        let app = XCUIApplication()
        app.launchArguments = ["-sampleChat", "components", "-appFont", "system", "-provisionalAlerts", "YES", "-AppleLanguages", "(en)"]
        app.launch()

        let use = app.buttons["Use these"].firstMatch
        XCTAssertTrue(use.waitForExistence(timeout: 15))
        use.tap()
        let typed = app.textViews.matching(NSPredicate(format: "value CONTAINS %@", "The component sent a result: \"Merge #2201\"")).firstMatch
        XCTAssertTrue(typed.waitForExistence(timeout: 5))

        app.buttons["Show code"].firstMatch.tap()
        XCTAssertTrue(app.buttons["Run component"].firstMatch.waitForExistence(timeout: 5))
    }

    /// It hears each key a moment later: none may be lost or come back.
    @MainActor
    func testTypingOutrunsTheComponent() {
        continueAfterFailure = false
        let app = XCUIApplication()
        app.launchArguments = ["-sampleChat", "components", "-appFont", "system", "-provisionalAlerts", "YES", "-AppleLanguages", "(en)"]
        app.launch()

        let note = app.textFields.matching(NSPredicate(format: "placeholderValue == %@", "Add a note")).firstMatch
        XCTAssertTrue(note.waitForExistence(timeout: 15))
        note.tap()
        note.typeText("after lunch, once the build is green")
        XCTAssertEqual(note.value as? String, "after lunch, once the build is green")
        app.segmentedControls.buttons["Merged"].firstMatch.tap()
        XCTAssertTrue(app.segmentedControls.buttons["Merged"].firstMatch.isSelected)
        let use = app.buttons["Use these"].firstMatch
        // The keyboard may cover it.
        for _ in 0..<3 where !use.isHittable { app.tables.firstMatch.swipeUp() }
        use.tap()
        let result = "\"note\":\"after lunch, once the build is green\""
        let typed = app.textViews.matching(NSPredicate(format: "value CONTAINS %@", result)).firstMatch
        XCTAssertTrue(typed.waitForExistence(timeout: 5))
    }
}
