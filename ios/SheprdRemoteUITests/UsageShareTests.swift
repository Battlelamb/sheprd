import XCTest

final class UsageShareTests: XCTestCase {
    @MainActor
    func testAllYouCardsAreVisibleBeforeChoosingOne() {
        checkPicker(tab: "you", designKey: "youCardDesign")
    }

    @MainActor
    func testAllCostCardsAreVisibleBeforeChoosingOne() {
        checkPicker(tab: "cost", designKey: "costCardDesign")
    }

    @MainActor
    func testMachinesOpensOnDailyHeatmaps() {
        let app = XCUIApplication()
        app.launchArguments = ["-demo", "YES", "-tab", "settings", "-openProviders", "YES",
                               "-provisionalAlerts", "YES", "-AppleLanguages", "(en)"]
        app.launch()
        let machines = app.buttons["Machines"]
        XCTAssertTrue(machines.waitForExistence(timeout: 10))
        machines.tap()
        XCTAssertTrue(app.buttons["Heatmap"].waitForExistence(timeout: 5))
        XCTAssertTrue(app.buttons["Heatmap"].isSelected)
        XCTAssertTrue(app.buttons["30d"].isSelected)
        app.swipeUp()
        let advice = app.staticTexts.matching(NSPredicate(format: "label CONTAINS 'daily peaks averaged'")).firstMatch
        XCTAssertTrue(advice.waitForExistence(timeout: 5))
    }

    @MainActor
    private func checkPicker(tab: String, designKey: String) {
        let app = XCUIApplication()
        app.launchArguments = ["-demo", "YES", "-tab", "settings", "-openProviders", "YES",
                               "-usageTab", tab, "-usageShare", "YES", "-\(designKey)", "grid",
                               "-provisionalAlerts", "YES", "-AppleLanguages", "(en)"]
        app.launch()

        let grid = app.buttons["Grid card"]
        XCTAssertTrue(grid.waitForExistence(timeout: 10))
        for name in ["Classic", "Receipt", "Story", "Grid"] {
            let card = app.buttons["\(name) card"]
            XCTAssertTrue(card.isHittable, name)
        }
        XCTAssertTrue(grid.isSelected)
        if tab == "you" {
            let replay = app.buttons["Replay card"]
            XCTAssertTrue(replay.isHittable)
            replay.tap()
            XCTAssertTrue(app.buttons["Copy Cover"].exists)
            XCTAssertTrue(app.buttons["Save Video"].exists)
            XCTAssertTrue(app.buttons["Share Video"].exists)
            app.buttons["Square card"].tap()
            XCTAssertTrue(app.buttons["Copy Image"].exists)
        }
        let story = app.buttons["Story card"]
        story.tap()
        XCTAssertTrue(story.isSelected)
        XCTAssertFalse(grid.isSelected)
        let copy = app.buttons["Copy Image"]
        XCTAssertTrue(copy.wait(for: \.isEnabled, toEqual: true, timeout: 5))
        copy.tap()
        XCTAssertTrue(app.staticTexts["Image copied"].waitForExistence(timeout: 5))
        XCTAssertTrue(app.buttons["Save Image"].isEnabled)
        XCTAssertTrue(app.buttons["Share"].isHittable)
    }
}
