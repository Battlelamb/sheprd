import SheprdRemoteCore
import SwiftUI
import UIKit
import XCTest
@testable import SheprdRemote

/// The design tokens as the app applies them (docs/mobile-design-system.md):
/// one hash for repository tints on both apps, and statuses and pull
/// request tones in their token colors.
@MainActor
final class DesignTokensTests: XCTestCase {
    /// Android's `Tokens.repoTint`: the sum of a name's code points, floored
    /// mod the palette's size.
    private func androidIndex(_ name: String) -> Int {
        let sum = name.unicodeScalars.reduce(0) { $0 + Int($1.value) }
        return ((sum % Tokens.repo.count) + Tokens.repo.count) % Tokens.repo.count
    }

    private func rgb(_ color: Color, _ style: UIUserInterfaceStyle = .dark) -> [Int] {
        var red: CGFloat = 0, green: CGFloat = 0, blue: CGFloat = 0, alpha: CGFloat = 0
        UIColor(color).resolvedColor(with: UITraitCollection(userInterfaceStyle: style))
            .getRed(&red, green: &green, blue: &blue, alpha: &alpha)
        return [red, green, blue].map { Int(($0 * 255).rounded()) }
    }

    func testRepositoryTintMatchesAndroidHash() {
        for name in ["sheprd", "moonframe", "herdr", "ios", "Ünïcødé", "🐑 flock", ""] {
            XCTAssertEqual(rgb(Tokens.repoTint(for: name)), rgb(Tokens.repo[androidIndex(name)]), name)
            XCTAssertEqual(rgb(RepositoryAvatar.tint(name)), rgb(Tokens.repoTint(for: name)), name)
        }
    }

    func testStatusesUseTokenColors() {
        let statuses: [(Home.AgentStatus, Color, Color)] = [
            (.blocked, Tokens.Status.blocked, Tokens.StatusInk.blocked), (.working, Tokens.Status.working, Tokens.StatusInk.working),
            (.done, Tokens.Status.done, Tokens.StatusInk.done), (.idle, Tokens.Status.idle, Tokens.StatusInk.idle),
            (.unknown, Tokens.Status.unknown, Tokens.StatusInk.unknown),
        ]
        for (status, fill, ink) in statuses {
            for style in [UIUserInterfaceStyle.light, .dark] {
                XCTAssertEqual(rgb(status.color, style), rgb(fill, style), status.label)
                XCTAssertEqual(rgb(status.ink, style), rgb(ink, style), status.label)
            }
        }
        XCTAssertEqual(rgb(Home.AgentStatus.working.color, .dark), [0xF5, 0xA6, 0x23])
        XCTAssertEqual(rgb(Home.AgentStatus.working.color, .light), [0xB6, 0x74, 0x00])
        XCTAssertEqual(rgb(Home.AgentStatus.working.ink, .light), [0x7B, 0x4E, 0x00])
    }

    func testBadgesShowOnlyForStatusesThatSaySomething() {
        XCTAssertEqual(Home.AgentStatus.blocked.badgeSymbol, "exclamationmark")
        XCTAssertEqual(Home.AgentStatus.working.badgeSymbol, "ellipsis")
        XCTAssertEqual(Home.AgentStatus.done.badgeSymbol, "checkmark")
        XCTAssertNil(Home.AgentStatus.idle.badgeSymbol)
        XCTAssertNil(Home.AgentStatus.unknown.badgeSymbol)
    }

    func testPullRequestTonesUseTokenColorsWithGlyphs() {
        let tones: [(Home.PullRequest.Tone, Color)] = [
            (.attention, Tokens.Tone.attention), (.held, Tokens.Tone.held), (.waiting, Tokens.Tone.waiting),
            (.queued, Tokens.Tone.queued), (.ready, Tokens.Tone.ready), (.merged, Tokens.Tone.merged), (.other, Tokens.Tone.other),
        ]
        for (tone, color) in tones {
            XCTAssertEqual(rgb(tone.color, .light), rgb(color, .light), tone.label)
            XCTAssertEqual(rgb(tone.color, .dark), rgb(color, .dark), tone.label)
            XCTAssertFalse(tone.symbol.isEmpty, tone.label)
        }
        XCTAssertEqual(rgb(Home.PullRequest.Tone.waiting.color, .light), [0xAE, 0x78, 0x00])
        XCTAssertEqual(rgb(Home.PullRequest.Tone.waiting.ink, .light), [0x77, 0x52, 0x00])
    }

    func testAgentTilesCoverTheSharedAgents() {
        for mark in ["agy", "claude", "codex", "copilot", "cursor", "gemini", "opencode", "pi"] {
            XCTAssertNotNil(Tokens.agent[mark], mark)
            XCTAssertTrue(AgentMark.all.contains(mark), mark)
        }
        XCTAssertEqual(rgb(Tokens.agent["gemini"]!), [0x42, 0x85, 0xF4])
    }

    func testNoGlyphBelowTheSmallestIconSize() {
        XCTAssertGreaterThanOrEqual(Tokens.Icon.xs, 13)
        XCTAssertGreaterThanOrEqual(Tokens.Size.iconCircle + 8, Tokens.Size.tapTargetIOS)
        XCTAssertGreaterThanOrEqual(HomeRowStyle.railSymbolSide, Tokens.Icon.xs)
    }
}
