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
        let story = app.buttons["Story card"]
        story.tap()
        XCTAssertTrue(story.isSelected)
        XCTAssertFalse(grid.isSelected)
        XCTAssertTrue(app.buttons["Share"].isHittable)
    }
}
