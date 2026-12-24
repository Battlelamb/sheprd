import MoonKit
import Observation
import os
import SheprdGitHub
import SheprdRemoteCore
import UIKit
import XCTest
@testable import SheprdRemote

/// Regression tests for the UIKit `UITableView` controllers across Workspaces,
/// Pull Requests, Issues, Chat, and the shared `ModelFollower`.
@MainActor
final class UIKitListTests: XCTestCase {
    func testModelFollowerDefersUpdatesWhileScrolling() {
        let follower = ModelFollower()
        var reads = 0
        var scrolling = false
        follower.read = { reads += 1 }
        follower.isScrolling = { scrolling }

        follower.refresh()
        XCTAssertEqual(reads, 1)
        XCTAssertFalse(follower.stale)

        scrolling = true
        follower.changed()
        XCTAssertTrue(follower.stale, "changes while scrolling must be deferred")
        XCTAssertEqual(reads, 1, "must not read while scrolling")

        scrolling = false
        follower.refresh()
        XCTAssertFalse(follower.stale)
        XCTAssertEqual(reads, 2)
    }

    func testWorkspacesStateBuildsAndFoldsComputers() {
        let model = AppModel()
        model.startDemo()
        let allIDs = model.fleet.machines.map(\.id)
        for id in allIDs where model.collapsed.computers.contains(id) {
            model.collapsed.computers.toggle(id)
        }
        defer {
            for id in allIDs where model.collapsed.computers.contains(id) {
                model.collapsed.computers.toggle(id)
            }
        }
        let openState = WorkspacesListState.build(model: model)
        XCTAssertFalse(openState.sections.isEmpty)
        XCTAssertGreaterThan(openState.openWorkspaces, 0)
        XCTAssertFalse(openState.machineIDs.isEmpty)

        // Last row in every non-empty section has no separator.
        for section in openState.sections where !section.rows.isEmpty {
            XCTAssertTrue(openState.unseparated.contains(section.rows.last!))
        }

        // Folding all computers drops workspace rows and reports `held` counts.
        for id in openState.machineIDs {
            model.collapsed.computers.toggle(id)
        }
        let folded = WorkspacesListState.build(model: model)
        XCTAssertEqual(folded.openWorkspaces, 0)
        XCTAssertEqual(folded.sections.count, openState.machineIDs.count)
        for section in folded.sections {
            if case let .machine(data) = section.kind {
                XCTAssertTrue(data.collapsed)
                XCTAssertNotNil(data.held)
            } else {
                XCTFail("folded computer should not emit child sections")
            }
        }
    }

    func testWorkspacesStyleHeightsAndCachedArt() {
        let traits = UITraitCollection(preferredContentSizeCategory: .large)
        let style = WorkspacesStyle(traits: traits)
        XCTAssertGreaterThanOrEqual(style.singleRowHeight, 44)
        XCTAssertGreaterThanOrEqual(style.doubleRowHeight, style.singleRowHeight)

        let avatar1 = style.repoAvatar("sheprd")
        let avatar2 = style.repoAvatar("sheprd")
        XCTAssertTrue(avatar1 === avatar2, "repo avatars should be cached")

        let mark1 = style.markImage(.blocked)
        let mark2 = style.markImage(.blocked)
        XCTAssertTrue(mark1 === mark2, "workspace status marks should be cached")
    }

    func testGitHubRowHeightsAndCachedArt() {
        let traits = UITraitCollection(preferredContentSizeCategory: .large)
        let style = GitHubRowStyle(traits: traits)
        let host = GitHubHost("github.com")!
        let pull = GitHubSearchPull(
            host: host, owner: "sheprd-labs", repo: "sheprd", number: 42,
            title: "Move Pull Requests and Issues lists to UITableView with cached layouts",
            isDraft: false, reviewDecision: .approved, author: "octocat",
            updatedAt: .now, headRefName: "feat/uikit", headOwner: "sheprd-labs",
            checks: .init(failing: 1, pending: 2, passed: 8)
        )
        let prRow = PullRequestRowData.make(id: "pr/42", pull: pull, showsAuthor: true, places: [], now: .now)
        let narrow = PullRequestRowCell.height(for: prRow, width: 320, style: style)
        let wide = PullRequestRowCell.height(for: prRow, width: 640, style: style)
        XCTAssertGreaterThan(narrow, 60)
        XCTAssertGreaterThanOrEqual(narrow, wide, "narrower width wraps at least as tall as wider width")

        let issue = GitHubSearchIssue(
            host: host, owner: "sheprd-labs", repo: "sheprd", number: 99,
            title: "Scroll stutter on long issue list",
            state: .open, stateReason: .none, author: "hubot",
            assignees: ["octocat"],
            labels: [GitHubIssueLabel(name: "ios", color: "0a84ff"), GitHubIssueLabel(name: "bug", color: "d73a4a")],
            commentCount: 5, updatedAt: .now, isAssignedToMe: true, isCreatedByMe: false
        )
        let issueRow = IssueRowData.make(id: "issue/99", issue: issue, places: [], repoComputers: ["studio"], now: .now)
        XCTAssertTrue(issueRow.hasThirdLine)
        XCTAssertGreaterThan(IssueRowCell.height(for: issueRow, width: 360, style: style), 80)

        let av1 = style.avatar(login: "octocat")
        let av2 = style.avatar(login: "octocat")
        XCTAssertTrue(av1 === av2, "author avatars should be cached")

        let pill1 = style.issueLabelPill(issue.labels[0])
        let pill2 = style.issueLabelPill(issue.labels[0])
        XCTAssertTrue(pill1 === pill2, "issue label pills should be cached")
    }

    func testPromptMenuCopiesOnlyTheCurrentPromptsWords() throws {
        let cell = ChatPromptCell(style: .default, reuseIdentifier: ChatPromptCell.reuseID)
        let style = ChatRowStyle(traits: cell.traitCollection)
        let menu = try XCTUnwrap(cell.contentView.interactions.compactMap { $0 as? UIContextMenuInteraction }.first)
        func show(_ text: String, promptsOnly: Bool) {
            cell.show(text: text, spoken: true, promptsOnly: promptsOnly, peeked: false,
                      collapsedMeta: "3 steps", bottomPadding: 12, style: style)
        }

        let picture = "/state/remote/uploads/oLvM3S2h3bnDdk7l3dToDw.jpg"
        let words = "Review :big[this]\n  and `that`"
        show("<pasted_content>\(picture) \(words)</pasted_content>", promptsOnly: true)
        XCTAssertEqual(cell.promptToCopy, words)
        XCTAssertNotNil(cell.contextMenuInteraction(menu, configurationForMenuAtLocation: .zero))

        show("Another turn", promptsOnly: false)
        XCTAssertEqual(cell.promptToCopy, "Another turn")
        XCTAssertNotNil(cell.contextMenuInteraction(menu, configurationForMenuAtLocation: .zero))

        show(picture, promptsOnly: true)
        XCTAssertNil(cell.promptToCopy)
        XCTAssertNil(cell.contextMenuInteraction(menu, configurationForMenuAtLocation: .zero))
    }

    func testCachedChatTextFollowsTheDisplayingAppearance() throws {
        let dark = UITraitCollection(userInterfaceStyle: .dark)
        let light = UITraitCollection(userInterfaceStyle: .light)
        let style = ChatRowStyle(traits: dark)
        let prompt = style.attributedPlainSized("Review this")
        let reply = style.attributedMarkdown("**Done**")
        for text in [prompt, reply] {
            let ink = try XCTUnwrap(text.attribute(.foregroundColor, at: 0, effectiveRange: nil) as? UIColor)
            for traits in [dark, light] {
                XCTAssertEqual(ink.resolvedColor(with: traits), UIColor.label.resolvedColor(with: traits))
            }
        }
    }

    func testChatRowStyleCachesMarkdownAndMeasuresPositiveHeights() {
        let traits = UITraitCollection(preferredContentSizeCategory: .large)
        let style = ChatRowStyle(traits: traits)
        let md1 = style.attributedMarkdown("Check `HomeListController` and :big[fast scrolling] with [docs](https://sheprd.org).")
        let md2 = style.attributedMarkdown("Check `HomeListController` and :big[fast scrolling] with [docs](https://sheprd.org).")
        XCTAssertTrue(md1 === md2, "inline markdown should be cached per style")

        let h1 = style.measureTextView(md1, width: 350)
        XCTAssertGreaterThan(h1, 16)

        let list = style.attributedList(
            ordered: false,
            start: 1,
            items: [
                MarkdownListItem(text: "First bullet with `code`", depth: 0, checked: nil),
                MarkdownListItem(text: "Nested task item", depth: 1, checked: true),
            ]
        )
        XCTAssertGreaterThan(style.measureTextView(list, width: 350), ceil(style.bodyFont.lineHeight) * 2)

        let codeH = ChatCodeCell.height(text: "let x = 1\nlet y = 2\nlet z = x + y", bottomPadding: 12, style: style)
        XCTAssertGreaterThan(codeH, 60)
    }

    func testChatTableControllerLoadsSampleTranscriptWithExactRowCount() {
        let model = AppModel()
        let store = ChatStore(key: .sample, sample: .sample)
        let controller = ChatTableController(key: .sample, store: store, model: model)
        let chrome = ChatChromeState()
        controller.chrome = chrome
        controller.loadViewIfNeeded()
        controller.view.frame = CGRect(x: 0, y: 0, width: 393, height: 852)
        controller.viewWillAppear(false)
        controller.view.layoutIfNeeded()

        XCTAssertGreaterThan(controller.table.numberOfRows(inSection: 0), 5)
        XCTAssertNotNil(chrome.latestPrompt)
        XCTAssertNotNil(chrome.latestTurnId)
    }

    /// A brief pins its goal, while the prompt panel gets the whole brief.
    func testABriefPinsItsGoalAndKeepsItsWholeText() {
        let brief = "Fix the widget refresh. It shows yesterday's forecast.\n\n## Steps\n- Read the fetch code\n- Add a test"
        let prompt = ChatChromeState.prompt(brief, brief: true)
        XCTAssertEqual(prompt.pinned, "Fix the widget refresh.")
        XCTAssertTrue(prompt.full.hasPrefix("Fix the widget refresh. It shows"), prompt.full)
        XCTAssertTrue(prompt.full.contains("Add a test"), prompt.full)

        let typed = ChatChromeState.prompt("Make the copy shorter.", brief: false)
        XCTAssertEqual(typed.pinned, "Make the copy shorter.")
        XCTAssertEqual(typed.full, typed.pinned)
    }

    func testStickyPromptTracksActiveTurnAndClearsWhenPromptVisible() {
        let rows: [StickyPrompt.Row] = [
            StickyPrompt.Row(turnId: 1, text: "First prompt", minY: 40, maxY: 100),
            StickyPrompt.Row(turnId: 3, text: "Second prompt", minY: 400, maxY: 460),
            StickyPrompt.Row(turnId: 4, text: "Steering prompt", minY: 460, maxY: 520),
        ]
        let resolve: (CGFloat) -> StickyPrompt? = { top in
            StickyPrompt.resolve(count: rows.count, viewportTop: top) { rows[$0] }
        }

        XCTAssertNil(StickyPrompt.resolve(count: 0, viewportTop: 100) { _ in nil })
        // Above or intersecting the first prompt -> nothing sticks.
        XCTAssertNil(resolve(0))
        XCTAssertNil(resolve(40))
        XCTAssertNil(resolve(99))
        // Inside turn 1's response -> turn 1 sticks.
        XCTAssertEqual(resolve(100), StickyPrompt(turnId: 1, text: "First prompt"))
        XCTAssertEqual(resolve(350), StickyPrompt(turnId: 1, text: "First prompt"))
        // Once turn 2's prompt reaches the top edge, turn 1 clears immediately.
        XCTAssertNil(resolve(400))
        XCTAssertNil(resolve(459))
        // Back-to-back steering prompt visible -> earlier prompt does not stick over it.
        XCTAssertNil(resolve(460))
        XCTAssertNil(resolve(519))
        // Inside turn 2's response -> steering prompt sticks.
        XCTAssertEqual(resolve(520), StickyPrompt(turnId: 4, text: "Steering prompt"))
        XCTAssertEqual(resolve(900), StickyPrompt(turnId: 4, text: "Steering prompt"))
        // Unlaid-out rows (zero height) never trigger a false pin.
        let zeroRow = StickyPrompt.Row(turnId: 9, text: "Empty", minY: 0, maxY: 0)
        XCTAssertNil(StickyPrompt.resolve(count: 1, viewportTop: 50) { _ in zeroRow })
        XCTAssertEqual(PinnedPrompt.oneLine("  First line\n\nsecond\tline  "), "First line second line")

        // PromptTextCache reuses cached values and prunes dropped prompts.
        var cache = PromptTextCache()
        // User prompts preserve literal Markdown and consume only size spans.
        let text = "Fix **bugs** :big[today]"
        let first = cache.resolve(text, brief: false)
        XCTAssertEqual(first.pinned, "Fix **bugs** today")
        XCTAssertEqual(first.full, first.pinned)
        XCTAssertEqual(cache.resolve(text, brief: false).pinned, first.pinned)
        _ = cache.resolve("Old prompt", brief: false)
        XCTAssertEqual(cache.count, 2)
        cache.retain([PromptTextCache.Key(text: text, isBrief: false)])
        XCTAssertEqual(cache.count, 1)
    }

    func testStickyPromptFollowsActiveTurnAcrossScrollAndPromptsOnly() {
        let longBody = Array(repeating: "Detailed explanation paragraph covering layout, caching, scroll behavior, and accessibility details for this turn.", count: 16).joined(separator: "\n\n")
        var transcript = Transcript(agent: "Codex")
        transcript.entries = [
            Entry(id: 1, kind: .user(text: "First turn prompt", files: 0)),
            Entry(id: 2, kind: .agent(text: longBody)),
            Entry(id: 3, kind: .user(text: "Second turn prompt", files: 0)),
            Entry(id: 4, kind: .agent(text: longBody)),
        ]
        let model = AppModel()
        let store = ChatStore(key: .sample, sample: transcript)
        let controller = ChatTableController(key: .sample, store: store, model: model)
        let chrome = ChatChromeState()
        controller.chrome = chrome
        controller.loadViewIfNeeded()
        controller.view.frame = CGRect(x: 0, y: 0, width: 393, height: 640)
        controller.viewWillAppear(false)
        controller.view.layoutIfNeeded()
        controller.table.layoutIfNeeded()

        // Initially scrolled to the bottom of turn 2 -> turn 2's prompt sticks.
        XCTAssertEqual(chrome.stickyPrompt, StickyPrompt(turnId: 3, text: "Second turn prompt"))

        // Scrolling slightly upward inside turn 2 keeps turn 2's prompt pinned.
        let bottomOffset = controller.table.contentOffset.y
        controller.scrollViewWillBeginDragging(controller.table)
        controller.table.contentOffset.y = max(0, bottomOffset - 60)
        controller.scrollViewDidScroll(controller.table)
        controller.scrollViewDidEndDragging(controller.table, willDecelerate: false)
        XCTAssertEqual(chrome.stickyPrompt, StickyPrompt(turnId: 3, text: "Second turn prompt"))

        // Jumping to turn 2's prompt brings it to the top and clears the sticky bar.
        chrome.scrollToPrompt(3, animated: false)
        controller.scrollViewDidScroll(controller.table)
        XCTAssertNil(chrome.stickyPrompt)

        // Scrolling into turn 1's response switches the sticky bar to turn 1's prompt.
        let turn2Top = controller.table.contentOffset.y
        controller.table.contentOffset.y = max(0, turn2Top - 250)
        controller.scrollViewDidScroll(controller.table)
        XCTAssertEqual(chrome.stickyPrompt, StickyPrompt(turnId: 1, text: "First turn prompt"))

        // Jumping to turn 1's prompt clears the sticky bar again.
        chrome.scrollToPrompt(1, animated: false)
        controller.scrollViewDidScroll(controller.table)
        XCTAssertNil(chrome.stickyPrompt)

        // Enabling prompts-only mode clears the sticky bar even while scrolled.
        controller.table.contentOffset.y = bottomOffset
        controller.scrollViewDidScroll(controller.table)
        XCTAssertEqual(chrome.stickyPrompt, StickyPrompt(turnId: 3, text: "Second turn prompt"))
        var filter = TurnFilterState()
        filter.promptsOnly = true
        controller.configure(.init(shownTurns: 5, filter: filter, problem: nil))
        controller.view.layoutIfNeeded()
        controller.table.layoutIfNeeded()
        controller.scrollViewDidScroll(controller.table)
        XCTAssertNil(chrome.stickyPrompt)
    }

    func testModelFollowerPauseSuppressesUpdatesUntilResumed() {
        let follower = ModelFollower()
        var reads = 0
        follower.read = { reads += 1 }

        follower.pause()
        follower.changed()
        follower.refresh()
        XCTAssertEqual(reads, 0, "paused follower must not read")

        follower.resume()
        XCTAssertEqual(reads, 1, "resuming follower triggers a fresh read")
    }

    func testFleetSignalsDeduplicatesUnchangedDemoChurn() {
        let model = AppModel()
        model.startDemo()
        let signals = model.fleet.signals
        let initialWaiting = signals.waiting
        let initialConnections = signals.connections
        let initialRepos = signals.gitHubRepositories

        let notified = OSAllocatedUnfairLock(initialState: 0)
        withObservationTracking {
            _ = signals.waiting
            _ = signals.connections
            _ = signals.gitHubRepositories
            _ = signals.filterWorkspaces
        } onChange: {
            notified.withLock { $0 += 1 }
        }
        // Re-syncing identical machine states must not notify observers.
        signals.update(from: model.fleet.machines)
        XCTAssertEqual(notified.withLock { $0 }, 0)
        XCTAssertEqual(signals.waiting, initialWaiting)
        XCTAssertEqual(signals.connections, initialConnections)
        XCTAssertEqual(signals.gitHubRepositories, initialRepos)
    }

    func testLabelLinkHitTestDetectsLinksOnlyWhenPresent() {
        let traits = UITraitCollection(preferredContentSizeCategory: .large)
        let style = ChatRowStyle(traits: traits)
        let withLink = style.attributedMarkdown("Visit [Sheprd](https://sheprd.org) now.")
        let plain = style.attributedMarkdown("Plain paragraph with `inline code` and **bold**.")
        XCTAssertTrue(LabelLinkHitTest.hasLinks(withLink))
        XCTAssertFalse(LabelLinkHitTest.hasLinks(plain))
    }

    func testChatScreenObserverShowsPushedQuestionWithoutTranscript() {
        let model = AppModel()
        let key = PaneKey(device: "offline-mac", pane: "pane-1")
        let store = ChatStore(key: key, cached: nil)
        let pushed = Permission(
            id: PermissionId(42),
            title: "Run tests?",
            options: [PermissionOption(id: "allow", kind: .allowOnce, name: "Allow")]
        )
        store.seedQuestion(pushed, live: false)
        XCTAssertNil(store.transcript)

        let observer = ChatScreenObserver(key: key, fallbackTitle: "Chat")
        observer.attach(store: store, model: model)
        XCTAssertEqual(observer.activeQuestion?.id, pushed.id)
        XCTAssertFalse(observer.hasTranscript)
        observer.detach()
    }

    func testMoonRowRepaintsUnchangedTextWhenAppearanceSwitches() throws {
        let row = Node(.fields(["type": .string("text"), "text": .string("Review requested")]))
        let canvas = MoonNodeCanvasView(frame: CGRect(x: 0, y: 0, width: 320, height: 64))
        let renderer = UIGraphicsImageRenderer(size: canvas.bounds.size)
        func render(_ appearance: UIUserInterfaceStyle) throws -> Data {
            let traits = UITraitCollection(userInterfaceStyle: appearance)
            let style = MoonNodeStyle(traits: traits, stylesheet: Stylesheet())
            canvas.show(style.layout(for: row, width: canvas.bounds.width))
            let image = renderer.image { _ in canvas.draw(canvas.bounds) }
            return try XCTUnwrap(image.pngData())
        }

        let dark = try render(.dark)
        XCTAssertNotEqual(try render(.light), dark)
        XCTAssertEqual(try render(.dark), dark)
    }

    func testMoonNodeLayoutWrapsTwoLineTitleAndCachesByDigest() {
        let traits = UITraitCollection(preferredContentSizeCategory: .large)
        let style = MoonNodeStyle(traits: traits, stylesheet: Stylesheet())
        let title = "Teleport: carry checkpoints across hosts and keep their labels when the worktree moves"
        let row = Node(.fields([
            "type": .string("link"),
            "route": .fields(["pull": .string("pr-1")]),
            "children": .bool(false),
        ]))
        XCTAssertTrue(MoonNodeLayout.canRenderNatively(row))

        let textNode = Node(.table(array: [
            .fields(["type": .string("text"), "text": .string(title), "lines": .number(2)]),
        ], fields: [
            "type": .string("column"),
            "gap": .number(5),
        ]))
        let narrow = style.layout(for: textNode, width: 260)
        let wide = style.layout(for: textNode, width: 900)
        let cached = style.layout(for: textNode, width: 260)
        XCTAssertTrue(narrow === cached, "MoonNodeStyle should cache compiled layouts by (digest, width)")
        XCTAssertGreaterThan(narrow.height, wide.height, "2-line title should wrap taller at narrow widths than single-line wide width")

        let buttonNode = Node(.fields(["type": .string("button"), "label": .string("Tap")]))
        XCTAssertFalse(MoonNodeLayout.canRenderNatively(buttonNode), "interactive buttons must fall back to MoonCanvas")
    }
}
