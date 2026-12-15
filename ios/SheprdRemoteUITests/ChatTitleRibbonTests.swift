import XCTest

final class ChatTitleRibbonTests: XCTestCase {
    @MainActor
    func testTitleOpensSessionSettings() {
        let app = XCUIApplication()
        app.launchArguments = ["-demo", "YES", "-demoChat", "c1", "-hideDemoBar", "YES", "-provisionalAlerts", "YES"]
        app.launch()
        let title = app.buttons["chat-session-title"]
        XCTAssertTrue(title.waitForExistence(timeout: 10))
        title.tap()
        XCTAssertTrue(app.navigationBars["Session"].waitForExistence(timeout: 5))
    }

    @MainActor
    func testFavoriteCanBeToggledFromChatAndSessionSheet() {
        let app = XCUIApplication()
        app.launchArguments = ["-demo", "YES", "-demoChat", "c1", "-hideDemoBar", "YES", "-provisionalAlerts", "YES"]
        app.launch()

        let ribbonStar = app.buttons["chat-favorite-button"]
        XCTAssertTrue(ribbonStar.waitForExistence(timeout: 10))
        XCTAssertEqual(ribbonStar.label, "Remove from Favorites")

        ribbonStar.tap()
        XCTAssertEqual(ribbonStar.label, "Add to Favorites")

        app.buttons["chat-session-title"].tap()
        XCTAssertTrue(app.navigationBars["Session"].waitForExistence(timeout: 5))

        let sessionStar = app.buttons["session-favorite-button"]
        XCTAssertTrue(sessionStar.waitForExistence(timeout: 5))
        XCTAssertEqual(sessionStar.label, "Add to Favorites")

        sessionStar.tap()
        XCTAssertEqual(sessionStar.label, "Remove from Favorites")
    }

    @MainActor
    func testScrollingUpHidesTopPillsAndScrollingDownShowsThem() {
        let app = XCUIApplication()
        app.launchArguments = ["-demo", "YES", "-demoChat", "c1", "-hideDemoBar", "YES", "-provisionalAlerts", "YES"]
        app.launch()

        let title = app.buttons["chat-session-title"]
        XCTAssertTrue(title.waitForExistence(timeout: 10))
        let pinnedPrompt = app.buttons["chat-pinned-prompt"]
        XCTAssertTrue(pinnedPrompt.waitForExistence(timeout: 5))

        // Dragging downward inside a long response hides the title ribbon while keeping the sticky prompt visible.
        let scroll = app.tables.firstMatch.exists ? app.tables.firstMatch : app.scrollViews.firstMatch
        XCTAssertTrue(scroll.waitForExistence(timeout: 5))
        let top = scroll.coordinate(withNormalizedOffset: CGVector(dx: 0.5, dy: 0.45))
        let lower = scroll.coordinate(withNormalizedOffset: CGVector(dx: 0.5, dy: 0.65))
        top.press(forDuration: 0.01, thenDragTo: lower)

        let gone = NSPredicate(format: "exists == false")
        expectation(for: gone, evaluatedWith: title)
        waitForExpectations(timeout: 5)
        XCTAssertTrue(pinnedPrompt.exists, "sticky prompt stays visible while scrolling up inside a response")

        // Dragging upward scrolls back down, brings the session ribbon back, and keeps the sticky prompt visible.
        lower.press(forDuration: 0.01, thenDragTo: top)
        XCTAssertTrue(title.waitForExistence(timeout: 5))
        XCTAssertTrue(pinnedPrompt.exists, "sticky prompt stays visible while scrolling down inside a response")

        // Tapping the sticky prompt jumps back to that prompt and clears the sticky bar.
        pinnedPrompt.tap()
        XCTAssertTrue(pinnedPrompt.waitForNonExistence(timeout: 5))
    }
}

/// A chat named after its latest prompt (the demo's `c5`) keeps its expandable
/// title ribbon and also pins a sticky bar once scrolled past the active prompt.
final class PromptTitleRibbonTests: XCTestCase {
    private let goToPrompt = "chat-prompt-reveal"

    @MainActor
    private func launch() -> (app: XCUIApplication, title: XCUIElement) {
        let app = XCUIApplication()
        app.launchArguments = ["-demo", "YES", "-demoChat", "c5", "-hideDemoBar", "YES", "-provisionalAlerts", "YES"]
        app.launch()
        return (app, app.buttons["chat-prompt-title"])
    }

    @MainActor
    func testTitleOpensThePromptAndGoingToItCloses() {
        let (app, title) = launch()
        XCTAssertTrue(title.waitForExistence(timeout: 10))
        XCTAssertEqual(title.value as? String, "Collapsed")

        // Sticky bar appears even on a chat named after its latest prompt.
        let pinnedPrompt = app.buttons["chat-pinned-prompt"]
        XCTAssertTrue(pinnedPrompt.waitForExistence(timeout: 5))
        XCTAssertTrue(pinnedPrompt.label.contains("Make the landing page copy shorter and friendlier."))

        title.tap()
        XCTAssertTrue(app.buttons[goToPrompt].waitForExistence(timeout: 5))
        XCTAssertEqual(title.value as? String, "Expanded")
        // Opening the prompt panel hides the sticky prompt bar underneath.
        XCTAssertTrue(pinnedPrompt.waitForNonExistence(timeout: 5))

        app.buttons[goToPrompt].tap()
        XCTAssertTrue(app.buttons[goToPrompt].waitForNonExistence(timeout: 5))
        XCTAssertEqual(title.value as? String, "Collapsed")
        XCTAssertFalse(pinnedPrompt.exists)
    }

    @MainActor
    func testStickyPromptSwitchesTurnsAndJumpsToSelectedPrompt() {
        let (app, title) = launch()
        XCTAssertTrue(title.waitForExistence(timeout: 10))

        let pinnedPrompt = app.buttons["chat-pinned-prompt"]
        XCTAssertTrue(pinnedPrompt.waitForExistence(timeout: 5))
        XCTAssertTrue(pinnedPrompt.label.contains("Make the landing page copy shorter and friendlier."))

        // Tapping the sticky bar jumps to turn 2's prompt and clears the bar.
        pinnedPrompt.tap()
        XCTAssertTrue(pinnedPrompt.waitForNonExistence(timeout: 5))

        // Dragging into turn 1's response updates the sticky bar to turn 1's prompt.
        let scroll = app.tables.firstMatch.exists ? app.tables.firstMatch : app.scrollViews.firstMatch
        XCTAssertTrue(scroll.waitForExistence(timeout: 5))
        let upper = scroll.coordinate(withNormalizedOffset: CGVector(dx: 0.5, dy: 0.35))
        let lower = scroll.coordinate(withNormalizedOffset: CGVector(dx: 0.5, dy: 0.75))
        upper.press(forDuration: 0.01, thenDragTo: lower)

        XCTAssertTrue(pinnedPrompt.waitForExistence(timeout: 5))
        XCTAssertTrue(pinnedPrompt.label.contains("Audit the landing page copy for clarity."))

        // Tapping again jumps to turn 1's prompt and clears the bar.
        pinnedPrompt.tap()
        XCTAssertTrue(pinnedPrompt.waitForNonExistence(timeout: 5))
    }

    @MainActor
    func testPanelTogglesFavoriteAndClosesOnATapOutside() {
        let (app, title) = launch()
        XCTAssertTrue(title.waitForExistence(timeout: 10))
        title.tap()

        let star = app.buttons["chat-favorite-button"]
        XCTAssertTrue(star.waitForExistence(timeout: 5))
        XCTAssertEqual(star.label, "Add to Favorites")
        star.tap()
        XCTAssertEqual(star.label, "Remove from Favorites")
        star.tap()

        app.buttons["Close the prompt"].firstMatch.coordinate(withNormalizedOffset: CGVector(dx: 0.5, dy: 0.5)).tap()
        XCTAssertTrue(star.waitForNonExistence(timeout: 5))
    }

    @MainActor
    func testATapOnTheComposerClosesThePanel() {
        let (app, title) = launch()
        XCTAssertTrue(title.waitForExistence(timeout: 10))
        title.tap()
        XCTAssertTrue(app.buttons[goToPrompt].waitForExistence(timeout: 5))

        app.coordinate(withNormalizedOffset: CGVector(dx: 0.5, dy: 0.93)).tap()
        XCTAssertTrue(app.buttons[goToPrompt].waitForNonExistence(timeout: 5))
        XCTAssertFalse(app.keyboards.firstMatch.exists)
    }
}

/// The prompts, activity, and session buttons are in every chat's bar,
/// whether or not the agent reported activity or its context use.
final class ChatBarButtonsTests: XCTestCase {
    @MainActor
    func testEveryChatKeepsItsThreeButtons() {
        // c5 reports no activity, c1 no context use, and c4 runs sub-agents.
        for chat in ["c5", "c1", "c4"] {
            let app = XCUIApplication()
            app.launchArguments = ["-demo", "YES", "-demoChat", chat, "-hideDemoBar", "YES", "-provisionalAlerts", "YES"]
            app.launch()
            let activity = app.buttons["chat-bar-activity"]
            XCTAssertTrue(activity.waitForExistence(timeout: 10), chat)
            for id in ["chat-bar-prompts", "chat-bar-activity", "chat-bar-session"] {
                XCTAssertTrue(app.buttons[id].isHittable, "\(id) in \(chat)")
            }

            activity.tap()
            XCTAssertTrue(app.navigationBars["Activity"].waitForExistence(timeout: 5), chat)
            app.navigationBars["Activity"].buttons["Close"].tap()
            XCTAssertTrue(app.navigationBars["Activity"].waitForNonExistence(timeout: 5), chat)

            app.buttons["chat-bar-session"].tap()
            XCTAssertTrue(app.navigationBars["Session"].waitForExistence(timeout: 5), chat)
        }
    }
}
