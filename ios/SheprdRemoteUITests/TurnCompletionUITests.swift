import XCTest

final class TurnCompletionUITests: XCTestCase {
    @MainActor
    func testDisclosureShowsTimingAndOnlyThisTurnsSteps() {
        continueAfterFailure = false
        let app = XCUIApplication()
        app.launchArguments = ["-demo", "YES", "-demoChat", "c1", "-hideDemoBar", "YES",
                               "-provisionalAlerts", "YES", "-AppleLanguages", "(en)"]
        app.launch()
        func capture(_ name: String) {
            let shot = XCTAttachment(screenshot: app.screenshot())
            shot.name = name
            shot.lifetime = .keepAlways
            add(shot)
        }
        let footer = app.buttons["turn-completion"].firstMatch
        XCTAssertTrue(footer.waitForExistence(timeout: 12))
        XCTAssertTrue(footer.label.contains("Finished in 4m 22s"), footer.label)
        XCTAssertTrue(app.buttons["review-changes"].firstMatch.waitForExistence(timeout: 5))
        let times = app.staticTexts["turn-times"].firstMatch
        XCTAssertFalse(times.exists)
        capture("Compact")
        footer.tap()
        XCTAssertTrue(times.waitForExistence(timeout: 5))
        let steps = app.buttons["turn-steps"].firstMatch
        XCTAssertTrue(steps.waitForExistence(timeout: 5))
        XCTAssertTrue(steps.label.contains("View 6 steps"), steps.label)
        XCTAssertTrue(steps.wait(for: \.isHittable, toEqual: true, timeout: 5))
        capture("Expanded")
        steps.tap()
        XCTAssertTrue(app.navigationBars["Turn steps"].waitForExistence(timeout: 5))
        XCTAssertTrue(app.staticTexts["Edit ForecastProvider.swift"].firstMatch.exists)
        capture("Steps")
        app.navigationBars.buttons["Done"].tap()
        footer.tap()
        XCTAssertTrue(times.waitForNonExistence(timeout: 5))
        XCTAssertTrue(app.buttons["review-changes"].firstMatch.exists)
    }
}
