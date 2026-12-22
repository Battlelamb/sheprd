import XCTest

final class PublicRelaySheetTests: XCTestCase {
    @MainActor
    func testDecliningAnAgentRelayRequest() {
        let app = XCUIApplication()
        app.launchArguments = ["-demo", "YES", "-tab", "settings", "-demoRelayRequest", "YES", "-provisionalAlerts", "YES"]
        app.launch()
        let approve = app.buttons["Approve relay"]
        XCTAssertTrue(approve.waitForExistence(timeout: 10))
        XCTAssertTrue(app.staticTexts["https://relay.example.org"].exists)
        let pending = XCTAttachment(screenshot: app.screenshot())
        pending.name = "Relay approval request"
        pending.lifetime = .keepAlways
        add(pending)
        app.buttons["Decline"].tap()
        XCTAssertFalse(approve.exists)
        XCTAssertTrue(app.buttons["Browse public relays"].exists)
    }

    @MainActor
    func testBrowseAndDismissKeepsManualEntryAvailable() {
        let app = XCUIApplication()
        app.launchArguments = ["-demo", "YES", "-tab", "settings", "-accountDetent", "large", "-openRelays", "YES", "-provisionalAlerts", "YES"]
        app.launch()
        let browse = app.buttons["Browse public relays"]
        XCTAssertTrue(browse.waitForExistence(timeout: 10))
        browse.tap()
        XCTAssertTrue(app.navigationBars["Public relays"].waitForExistence(timeout: 5))
        app.buttons["Done"].tap()
        XCTAssertTrue(browse.waitForExistence(timeout: 5))
        let address = app.textFields.firstMatch
        for _ in 0..<6 where !(address.exists && address.isHittable) { app.swipeUp(velocity: .slow) }
        XCTAssertTrue(address.isHittable)
        address.tap()
        address.typeText("relay.example.org")
        XCTAssertTrue(app.buttons["Add Relay"].isEnabled)
    }
}
