import XCTest

/// Verifies that changing Settings > Font & Text Size's Text Size segmented
/// control keeps the user on Font & Text Size (rather than jumping back to
/// Home) and actually rescales text in both SwiftUI and UIKit screens.
final class FontSettingsTests: XCTestCase {
    @MainActor
    func testTextSizeSegmentedControlStaysOnScreenAndRescalesText() throws {
        continueAfterFailure = false
        let app = XCUIApplication()
        app.launchArguments = [
            "-demo", "YES", "-hideDemoBar", "YES", "-tab", "settings",
            "-AppleLanguages", "(en)",
            // Pin the system baseline to iOS's default Large category so
            // Standard vs. Extra Large comparisons do not depend on simulator
            // Accessibility settings.
            "-UIPreferredContentSizeCategoryName", "UICTContentSizeCategoryL",
        ]
        app.launch()

        // `-tab settings` opens the account sheet, where Settings lives.
        let navTitle = app.navigationBars["Font & Text Size"]
        openFontSettings(app)

        let extraLarge = app.segmentedControls.buttons["Extra Large"]
        let compact = app.segmentedControls.buttons["Compact"]
        let standard = app.segmentedControls.buttons["Standard"]
        XCTAssertTrue(standard.waitForExistence(timeout: 5))
        if !standard.isSelected { standard.tap() }

        let preview = app.staticTexts["The quick brown fox jumps over 0123456789 -> != []"]
        XCTAssertTrue(preview.waitForExistence(timeout: 5))
        let standardHeight = preview.frame.height
        attachScreenshot(app, "font-settings-standard")
        XCTAssertTrue(extraLarge.waitForExistence(timeout: 5))

        extraLarge.tap()
        XCTAssertTrue(navTitle.waitForExistence(timeout: 2), "Tapping Extra Large must not pop back to Home")
        XCTAssertTrue(extraLarge.isSelected)
        let extraLargePreviewHeight = preview.frame.height
        XCTAssertGreaterThan(extraLargePreviewHeight, standardHeight, "Extra Large preview should grow")
        attachScreenshot(app, "font-settings-extra-large")

        // Verify Home's UIKit list also rescaled to Extra Large.
        closeSheet(app)
        let homeTab = app.tabBars.buttons["Home"]
        XCTAssertTrue(homeTab.waitForExistence(timeout: 5))
        homeTab.tap()
        let firstCell = app.tables.cells.firstMatch
        XCTAssertTrue(firstCell.waitForExistence(timeout: 5))
        let extraLargeCellHeight = firstCell.frame.height
        attachScreenshot(app, "home-agents-extra-large")

        // Back to Font & Text Size through the avatar, and switch to Compact.
        app.buttons["account"].firstMatch.tap()
        openFontSettings(app)
        compact.tap()
        XCTAssertTrue(navTitle.waitForExistence(timeout: 2), "Tapping Compact must not pop back to Home")
        XCTAssertTrue(compact.isSelected)
        let compactPreviewHeight = preview.frame.height
        XCTAssertLessThan(compactPreviewHeight, extraLargePreviewHeight, "Compact preview should shrink")
        attachScreenshot(app, "font-settings-compact")

        closeSheet(app)
        homeTab.tap()
        XCTAssertTrue(firstCell.waitForExistence(timeout: 5))
        let compactCellHeight = firstCell.frame.height
        XCTAssertLessThan(compactCellHeight, extraLargeCellHeight, "Home list rows should shrink in Compact text size")
        attachScreenshot(app, "home-agents-compact")

        // Restore Standard so we leave defaults clean.
        app.buttons["account"].firstMatch.tap()
        openFontSettings(app)
        XCTAssertTrue(standard.waitForExistence(timeout: 5))
        standard.tap()
        XCTAssertTrue(navTitle.waitForExistence(timeout: 2), "Tapping Standard must not pop back to Home")
        XCTAssertTrue(standard.isSelected)
        // A swipe across the page can pick a typeface, which every later
        // test would then be laid out in.
        app.buttons.matching(NSPredicate(format: "label BEGINSWITH %@", "System")).firstMatch.tap()
        XCTAssertTrue(app.staticTexts["Sheprd · System"].waitForExistence(timeout: 2))
    }

    /// Scrolls the open account sheet up to Font & Text Size and opens it;
    /// the sheet may already show it, as it reopens where it was left.
    @MainActor
    private func openFontSettings(_ app: XCUIApplication) {
        if app.navigationBars["Font & Text Size"].waitForExistence(timeout: 2) { return }
        let fontRow = app.buttons.matching(NSPredicate(format: "label BEGINSWITH %@", "Font & Text Size")).firstMatch
        for _ in 0..<6 where !(fontRow.exists && fontRow.isHittable) { app.swipeUp() }
        XCTAssertTrue(fontRow.waitForExistence(timeout: 10), "Settings should list Font & Text Size")
        fontRow.tap()
        XCTAssertTrue(app.navigationBars["Font & Text Size"].waitForExistence(timeout: 5), "Should open Font & Text Size")
    }

    /// Swipes the account sheet away, back to the tabs.
    @MainActor
    private func closeSheet(_ app: XCUIApplication) {
        app.navigationBars.firstMatch.swipeDown(velocity: .fast)
        XCTAssertTrue(app.buttons["account"].firstMatch.waitForExistence(timeout: 5))
    }

    @MainActor
    private func attachScreenshot(_ app: XCUIApplication, _ name: String) {
        let shot = XCTAttachment(screenshot: app.screenshot())
        shot.name = name
        shot.lifetime = .keepAlways
        add(shot)
    }
}
