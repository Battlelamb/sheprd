import UIKit
import XCTest

final class ComputerHardwareTests: XCTestCase {
    /// A computer's page lists its core count and memory total, which the
    /// demo's Studio sends with its load.
    @MainActor
    func testTheComputerPageShowsCoresAndMemory() throws {
        try XCTSkipUnless(UIDevice.current.userInterfaceIdiom == .phone, "Opens the page from the iPhone's Workspaces tab.")
        continueAfterFailure = false
        let app = XCUIApplication()
        app.launchArguments = ["-demo", "YES", "-hideDemoBar", "YES", "-tab", "workspaces",
                               "-provisionalAlerts", "YES", "-AppleLanguages", "(en)"]
        app.launch()
        let more = app.buttons["Studio actions"].firstMatch
        XCTAssertTrue(more.waitForExistence(timeout: 10))
        // Listed twice, by the table and by its section header, and only one
        // of them counts as hittable.
        more.coordinate(withNormalizedOffset: CGVector(dx: 0.5, dy: 0.5)).tap()
        app.buttons["Computer Details"].tap()
        // A labelled row reads its value as one element or two, so look
        // for the text in labels and values alike.
        func shows(_ text: String) -> Bool {
            app.descendants(matching: .any)
                .matching(NSPredicate(format: "label CONTAINS %@ OR value CONTAINS %@", text, text))
                .firstMatch.exists
        }
        XCTAssertTrue(app.staticTexts["Cores"].waitForExistence(timeout: 5))
        XCTAssertTrue(shows("12"))
        XCTAssertTrue(shows("Memory"))
        XCTAssertTrue(shows("64 GB"))
        let shot = XCTAttachment(screenshot: app.screenshot())
        shot.name = "Computer page with cores and memory"
        shot.lifetime = .keepAlways
        add(shot)
    }

    /// The page charts the computer's busy peaks, and switching the range
    /// redraws them.
    @MainActor
    func testTheComputerPageChartsUsageByRange() throws {
        try XCTSkipUnless(UIDevice.current.userInterfaceIdiom == .phone, "Opens the page from the iPhone's Workspaces tab.")
        continueAfterFailure = false
        let app = XCUIApplication()
        app.launchArguments = ["-demo", "YES", "-hideDemoBar", "YES", "-tab", "workspaces",
                               "-provisionalAlerts", "YES", "-AppleLanguages", "(en)"]
        app.launch()
        let more = app.buttons["Studio actions"].firstMatch
        XCTAssertTrue(more.waitForExistence(timeout: 10))
        // Listed twice, by the table and by its section header, and only one
        // of them counts as hittable.
        more.coordinate(withNormalizedOffset: CGVector(dx: 0.5, dy: 0.5)).tap()
        app.buttons["Computer Details"].tap()
        let cpu = app.descendants(matching: .any).matching(NSPredicate(format: "label BEGINSWITH 'CPU, busiest'")).firstMatch
        let week = app.buttons["7d"]
        XCTAssertTrue(app.staticTexts["Cores"].waitForExistence(timeout: 5))
        for _ in 0..<6 where !(week.exists && week.isHittable) { app.swipeUp(velocity: .slow) }
        XCTAssertTrue(cpu.waitForExistence(timeout: 5))
        week.tap()
        XCTAssertTrue(app.staticTexts["A bar per 4 hours, each its busiest half hour."].waitForExistence(timeout: 5))
        let shot = XCTAttachment(screenshot: app.screenshot())
        shot.name = "Computer page usage over 7 days"
        shot.lifetime = .keepAlways
        add(shot)
    }

    /// Settings > Computers shows a compact Total Usage row at the top beside
    /// the computer rows (each with historical CPU/MEM strips); tapping Total
    /// Usage pushes the full combined usage screen onto the navigation stack.
    @MainActor
    func testComputersListingShowsCombinedAndPerComputerUsage() throws {
        try XCTSkipUnless(UIDevice.current.userInterfaceIdiom == .phone, "Opens Settings > Computers on iPhone.")
        continueAfterFailure = false
        let app = XCUIApplication()
        app.launchArguments = ["-demo", "YES", "-hideDemoBar", "YES", "-tab", "settings",
                               "-provisionalAlerts", "YES", "-AppleLanguages", "(en)"]
        app.launch()
        let computersRow = app.buttons.matching(NSPredicate(format: "label CONTAINS 'Computers'")).firstMatch
        XCTAssertTrue(computersRow.waitForExistence(timeout: 10))
        computersRow.tap()

        let totalUsageRow = app.buttons.matching(NSPredicate(
            format: "label CONTAINS 'Total Usage' AND label CONTAINS 'CPU history, busiest' AND label CONTAINS 'MEM history, busiest'"
        )).firstMatch
        XCTAssertTrue(totalUsageRow.waitForExistence(timeout: 5))

        let studioRow = app.buttons.matching(NSPredicate(
            format: "label CONTAINS 'Studio' AND label CONTAINS 'CPU history, busiest' AND label CONTAINS 'MEM history, busiest'"
        )).firstMatch
        let laptopRow = app.buttons.matching(NSPredicate(
            format: "label CONTAINS 'MacBook Air' AND label CONTAINS 'CPU history, busiest' AND label CONTAINS 'MEM history, busiest'"
        )).firstMatch
        XCTAssertTrue(studioRow.waitForExistence(timeout: 5))
        XCTAssertTrue(laptopRow.waitForExistence(timeout: 5))
        XCTAssertTrue(studioRow.label.contains("Disk 96 percent used, 40"))
        XCTAssertTrue(studioRow.label.contains("GB free"))
        XCTAssertFalse(laptopRow.label.contains("percent used,"))

        let listingShot = XCTAttachment(screenshot: app.screenshot())
        listingShot.name = "Computers listing compact total usage"
        listingShot.lifetime = .keepAlways
        add(listingShot)

        totalUsageRow.tap()
        func combinedLabel(_ unit: String) -> XCUIElement {
            app.staticTexts.matching(NSPredicate(format: "label CONTAINS %@", "Busiest half hour per \(unit) · 2 of 2 computers")).firstMatch
        }
        XCTAssertTrue(combinedLabel("30 minutes").waitForExistence(timeout: 5))
        XCTAssertTrue(app.buttons["Heatmap"].isSelected)
        app.buttons["Lines"].tap()
        XCTAssertTrue(app.buttons["Lines"].isSelected)
        let combinedCPU = app.descendants(matching: .any)
            .matching(NSPredicate(format: "label BEGINSWITH 'CPU, busiest'")).firstMatch
        let combinedMem = app.descendants(matching: .any)
            .matching(NSPredicate(format: "label BEGINSWITH 'Memory, busiest'")).firstMatch
        XCTAssertTrue(combinedCPU.waitForExistence(timeout: 5))
        XCTAssertTrue(combinedMem.waitForExistence(timeout: 5))

        let detailShot = XCTAttachment(screenshot: app.screenshot())
        detailShot.name = "Total Usage pushed screen 24h"
        detailShot.lifetime = .keepAlways
        add(detailShot)

        let week = app.buttons["7d"]
        XCTAssertTrue(week.waitForExistence(timeout: 5))
        week.tap()
        XCTAssertTrue(combinedLabel("4 hours").waitForExistence(timeout: 5))
        app.buttons["Bars"].tap()
        XCTAssertTrue(app.buttons["Bars"].isSelected)

        let weekShot = XCTAttachment(screenshot: app.screenshot())
        weekShot.name = "Total Usage pushed screen 7d"
        weekShot.lifetime = .keepAlways
        add(weekShot)
    }
}
