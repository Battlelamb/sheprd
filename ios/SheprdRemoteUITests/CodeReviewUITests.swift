import XCTest

final class CodeReviewUITests: XCTestCase {
    @MainActor
    func testFilterThenQuoteIntoExistingDraft() {
        let app = XCUIApplication()
        app.launchArguments = ["-demo", "YES", "-demoChat", "c1", "-draft", "Keep this draft.",
                               "-hideDemoBar", "YES", "-provisionalAlerts", "YES", "-AppleLanguages", "(en)"]
        app.launch()
        func tap(_ element: XCUIElement) {
            XCTAssertTrue(element.waitForExistence(timeout: 10))
            element.tap()
        }
        tap(app.buttons["review-changes"].firstMatch)
        // A tap on the row's middle, its label, does not flip a switch.
        let hideTests = app.switches["Hide test files"].firstMatch
        XCTAssertTrue(hideTests.waitForExistence(timeout: 10))
        hideTests.coordinate(withNormalizedOffset: CGVector(dx: 0.9, dy: 0.5)).tap()
        let tests = app.buttons.matching(NSPredicate(format: "label CONTAINS %@", "ForecastWidgetTests.swift")).firstMatch
        XCTAssertFalse(tests.exists)
        // Read with its row's count, "1 hidden · 0 pending, Show all".
        tap(app.buttons.matching(NSPredicate(format: "label ENDSWITH %@", "Show all")).firstMatch)
        XCTAssertTrue(tests.waitForExistence(timeout: 5))
        tap(app.buttons.matching(NSPredicate(format: "label CONTAINS %@", "RefreshTask.swift")).firstMatch)
        tap(app.buttons["review-line-1"].firstMatch)
        tap(app.buttons["Quote"].firstMatch)
        XCTAssertTrue(app.staticTexts["Keep this draft."].waitForExistence(timeout: 5))
        tap(app.buttons["Append to draft"].firstMatch)
        let appended = NSPredicate(format: "value BEGINSWITH %@ AND value CONTAINS %@", "Keep this draft.", "RefreshTask.swift")
        XCTAssertTrue(app.textViews.matching(appended).firstMatch.waitForExistence(timeout: 5))
    }

    @MainActor
    func testTurnCommentKeepsTheComposerDraftSeparate() {
        continueAfterFailure = false
        let app = XCUIApplication()
        let draft = "Update the docs too."
        app.launchArguments = ["-demo", "YES", "-demoChat", "c1", "-hideDemoBar", "YES",
                               "-draft", draft, "-provisionalAlerts", "YES", "-AppleLanguages", "(en)"]
        app.launch()
        func tap(_ element: XCUIElement) {
            XCTAssertTrue(element.waitForExistence(timeout: 10), element.description)
            element.tap()
        }
        func capture(_ name: String) {
            let image = XCTAttachment(screenshot: app.screenshot())
            image.name = name
            image.lifetime = .keepAlways
            add(image)
        }
        XCTAssertTrue(app.buttons["review-changes"].firstMatch.waitForExistence(timeout: 10))
        capture("Completed response")
        tap(app.buttons["review-changes"].firstMatch)
        XCTAssertTrue(app.segmentedControls.buttons["Latest turn"].waitForExistence(timeout: 5))
        let compare = app.segmentedControls.buttons
        tap(compare["Branch"])
        XCTAssertTrue(compare["Branch"].isSelected)
        tap(compare["Uncommitted"])
        XCTAssertTrue(compare["Uncommitted"].isSelected)
        tap(compare["Latest turn"])
        capture("Turn changes")
        tap(app.buttons.matching(NSPredicate(format: "label CONTAINS %@", "RefreshTask.swift")).firstMatch)
        tap(app.buttons["review-line-1"].firstMatch)
        tap(app.buttons["review-line-2"].firstMatch)
        capture("Line selection")
        tap(app.buttons["Comment"].firstMatch)
        let field = app.descendants(matching: .any)["review-comment"].firstMatch
        tap(field)
        field.typeText("Check the revision first.")
        tap(app.buttons["Add comment"].firstMatch)
        tap(app.navigationBars.buttons.element(boundBy: 0))
        tap(app.buttons["review-comments"].firstMatch)
        XCTAssertTrue(app.staticTexts["Check the revision first."].waitForExistence(timeout: 5))
        XCTAssertTrue(app.staticTexts[draft].exists)
        capture("Review preview")
        tap(app.buttons["Send to this chat"])
        // Demo computers refuse all sends. The review and the composer survive it.
        XCTAssertTrue(app.staticTexts["review-error"].waitForExistence(timeout: 5))
        XCTAssertTrue(app.staticTexts["Check the revision first."].exists)
        XCTAssertTrue(app.staticTexts[draft].exists)
    }
}
