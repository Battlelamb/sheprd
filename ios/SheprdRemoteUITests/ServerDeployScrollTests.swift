import XCTest

final class ServerDeployScrollTests: XCTestCase {
    /// The form's rows open their pages, the next step stays in reach at
    /// the bottom, and a running deploy shows its steps at the top.
    @MainActor
    func testServerDeployPagesAndProgressAtTop() {
        let app = launch()

        // Size: search, choose, and land back on the form showing the choice.
        app.buttons["server-deploy-all-sizes"].tap()
        XCTAssertTrue(app.navigationBars["Size"].waitForExistence(timeout: 5))
        let search = app.searchFields.firstMatch
        XCTAssertTrue(search.waitForExistence(timeout: 5))
        search.tap()
        search.typeText("monster")
        let monster = app.buttons.matching(NSPredicate(format: "label BEGINSWITH %@", "Monster")).firstMatch
        XCTAssertTrue(monster.waitForExistence(timeout: 5))
        monster.tap()
        XCTAssertTrue(app.navigationBars["Deploy Server"].waitForExistence(timeout: 5))
        XCTAssertTrue(app.staticTexts["Monster"].exists, "The size row shows the size chosen")

        // Region: choosing one returns to the form, which names it.
        app.buttons["server-deploy-region"].tap()
        XCTAssertTrue(app.navigationBars["Region"].waitForExistence(timeout: 5))
        app.buttons.matching(NSPredicate(format: "label BEGINSWITH %@", "Frankfurt 1")).firstMatch.tap()
        XCTAssertTrue(app.navigationBars["Deploy Server"].waitForExistence(timeout: 5))
        XCTAssertTrue(app.staticTexts["Frankfurt 1"].exists)

        // Deploy sits in the bar, in reach without scrolling.
        let deployButton = app.buttons["server-deploy-button"]
        XCTAssertTrue(deployButton.isHittable, "Deploy must be in reach at the bottom")
        deployButton.tap()

        let cancelButton = app.buttons["Cancel Deploy"]
        XCTAssertTrue(cancelButton.waitForExistence(timeout: 5))
        XCTAssertTrue(app.staticTexts["Creating DigitalOcean droplet…"].exists)
        XCTAssertTrue(cancelButton.isHittable, "The steps show at the top while deploying")
        XCTAssertFalse(app.buttons["server-deploy-all-sizes"].exists, "The steps replace the form")
        XCTAssertTrue(app.navigationBars["Deploy Server"].buttons["Hide"].exists)

        cancelButton.tap()
        XCTAssertFalse(cancelButton.exists)
        XCTAssertTrue(deployButton.waitForExistence(timeout: 5))
        XCTAssertTrue(deployButton.isEnabled)

        // The account comes last.
        let signOutButton = app.buttons["server-deploy-sign-out"]
        for _ in 0..<4 where !signOutButton.isHittable {
            app.swipeUp()
        }
        XCTAssertTrue(signOutButton.isHittable)
    }

    /// A rejected token says why on its own page; a saved one closes it.
    @MainActor
    func testTokenPageShowsRejectionThenCloses() {
        let app = launch(state: "signedOut")

        XCTAssertTrue(app.buttons["server-deploy-sign-in"].isHittable)
        app.buttons["server-deploy-use-token"].tap()
        XCTAssertTrue(app.navigationBars["API Token"].waitForExistence(timeout: 5))

        let field = app.secureTextFields["server-deploy-token"]
        XCTAssertTrue(field.waitForExistence(timeout: 5))
        field.tap()
        field.typeText("dop_v1_wrong")
        app.buttons["server-deploy-save-token"].tap()
        XCTAssertTrue(app.descendants(matching: .any)["server-deploy-token-error"].waitForExistence(timeout: 5))
        XCTAssertTrue(app.navigationBars["API Token"].exists, "A rejected token stays on its page")

        field.tap()
        field.typeText(String(repeating: XCUIKeyboardKey.delete.rawValue, count: 16) + "demo")
        app.buttons["server-deploy-save-token"].tap()

        XCTAssertTrue(app.navigationBars["Deploy Server"].waitForExistence(timeout: 5), "A saved token closes its page")
        XCTAssertTrue(app.buttons["server-deploy-button"].waitForExistence(timeout: 5))
    }

    /// Hiding a running deploy lands on Workspaces, which lists the new server
    /// before it has installed anything or paired.
    @MainActor
    func testHiddenDeployShowsInWorkspaces() {
        startDeployThenClose(named: "Deploying server in Workspaces") { app in
            app.navigationBars["Deploy Server"].buttons["Hide"].tap()
        }
    }

    /// Swiping the sheet away lands on Workspaces too.
    @MainActor
    func testSwipedAwayDeployShowsInWorkspaces() {
        startDeployThenClose(named: "Swiped deploy in Workspaces") { app in
            // Drag the sheet by its title bar, as a person pulls it down.
            let bar = app.navigationBars["Deploy Server"].coordinate(withNormalizedOffset: CGVector(dx: 0.5, dy: 0.5))
            bar.press(forDuration: 0.05, thenDragTo: app.coordinate(withNormalizedOffset: CGVector(dx: 0.5, dy: 0.98)))
        }
    }

    @MainActor
    private func launch(state: String? = nil) -> XCUIApplication {
        let app = XCUIApplication()
        app.launchArguments = [
            "-demo", "YES",
            "-openPair", "YES",
            "-openServerDeploy", "YES",
            "-demoServerDeploy", "YES",
            "-provisionalAlerts", "YES",
        ]
        if let state {
            app.launchArguments += ["-demoServerDeployState", state]
        }
        app.launch()
        XCTAssertTrue(app.navigationBars["Deploy Server"].waitForExistence(timeout: 10))
        // The pairing screen beneath asks for the camera on a new simulator,
        // and the question covers the sheet.
        let camera = XCUIApplication(bundleIdentifier: "com.apple.springboard").alerts.buttons["Allow"].firstMatch
        if camera.waitForExistence(timeout: 2) { camera.tap() }
        return app
    }

    @MainActor
    private func startDeployThenClose(named name: String, close: (XCUIApplication) -> Void) {
        let app = launch()
        let deployButton = app.buttons["server-deploy-button"]
        XCTAssertTrue(deployButton.isHittable)
        deployButton.tap()
        XCTAssertTrue(app.buttons["Cancel Deploy"].waitForExistence(timeout: 5))

        close(app)
        // The sheet shows the same step text, so it must be gone before the row counts.
        XCTAssertTrue(
            app.navigationBars["Deploy Server"].waitForNonExistence(timeout: 5),
            "Closing the deploy sheet must dismiss it"
        )

        let row = app.descendants(matching: .any)
            .matching(NSPredicate(format: "label CONTAINS %@", "Creating DigitalOcean droplet"))
            .firstMatch
        XCTAssertTrue(row.waitForExistence(timeout: 5), "Workspaces must list the server being deployed")
        XCTAssertTrue(row.isHittable)

        let shot = XCTAttachment(screenshot: app.screenshot())
        shot.name = name
        shot.lifetime = .keepAlways
        add(shot)
    }
}
