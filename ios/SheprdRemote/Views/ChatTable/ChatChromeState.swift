import Observation
import SheprdFleetLog
import SheprdRemoteCore
import SwiftUI
import UIKit

/// Caches plain and pinned prompt text by raw prompt text and brief state so
/// live transcript ticks never re-parse unchanged prompts on the main thread.
struct PromptTextCache: Sendable {
    struct Key: Hashable, Sendable {
        let text: String
        let isBrief: Bool
    }

    private var entries: [Key: (pinned: String, full: String)] = [:]

    var count: Int { entries.count }

    mutating func resolve(_ text: String, brief: Bool) -> (pinned: String, full: String) {
        let key = Key(text: text, isBrief: brief)
        if let cached = entries[key] { return cached }
        let value = ChatChromeState.prompt(text, brief: brief)
        entries[key] = value
        return value
    }

    mutating func retain(_ active: Set<Key>) {
        if entries.count > active.count {
            entries = entries.filter { active.contains($0.key) }
        }
    }
}

/// The prompt for whichever response is currently scrolled into view.
struct StickyPrompt: Equatable, Sendable {
    struct Row: Sendable {
        let turnId: EntryId
        let text: String
        let minY: CGFloat
        let maxY: CGFloat
    }

    let turnId: EntryId
    let text: String

    /// Resolves the prompt owning the content at `viewportTop` from prompts in ascending
    /// table order, walking backwards so reading the latest turn checks only one row.
    nonisolated static func resolve(count: Int, viewportTop: CGFloat, row: (Int) -> Row?) -> StickyPrompt? {
        guard count > 0 else { return nil }
        for index in stride(from: count - 1, through: 0, by: -1) {
            guard let item = row(index), item.maxY > item.minY else { continue }
            if item.minY > viewportTop { continue }
            // The active turn's prompt is still visible at the top of the viewport.
            if item.maxY > viewportTop { return nil }
            return StickyPrompt(turnId: item.turnId, text: item.text)
        }
        return nil
    }
}

/// Chrome state published by `ChatTableController` to the SwiftUI overlays
/// (`PinnedPrompt`, jump-to-bottom button) only when a value actually flips,
/// so scrolling never triggers SwiftUI layout passes.
@MainActor
@Observable
final class ChatChromeState {
    private(set) var away = false
    private(set) var findingMessage = false
    private(set) var stickyPrompt: StickyPrompt?
    private(set) var topBarsHidden = false
    /// The latest prompt as pinned: a brief's goal alone.
    private(set) var latestPrompt: String?
    /// The latest prompt whole, a brief included, as the prompt panel shows it.
    private(set) var latestPromptFull: String?
    private(set) var latestTurnId: EntryId?
    @ObservationIgnored weak var controller: ChatTableController?

    func update(away: Bool, stickyPrompt: StickyPrompt?, topBarsHidden: Bool) {
        if self.away != away { self.away = away }
        if self.stickyPrompt != stickyPrompt { self.stickyPrompt = stickyPrompt }
        if self.topBarsHidden != topBarsHidden { self.topBarsHidden = topBarsHidden }
    }

    /// Navigation can precede the first snapshot on a cold subscription.
    func reveal(_ target: ChatJumps.Target, in store: ChatStore, shownTurns: Binding<Int>) async -> Bool {
        var previous: [Entry]?
        var previousID: EntryId?
        defer { findingMessage = false }
        for attempt in 0..<50 {
            guard !Task.isCancelled else { return false }
            if attempt == 2 { findingMessage = true }
            if let transcript = store.transcript {
                let id = target.resolve(in: transcript)
                if controller?.scrollToResponse(id) == true { return true }
                if previousID != id || previous != transcript.entries {
                    previous = transcript.entries
                    previousID = id
                    shownTurns.wrappedValue = TurnFilterState.expandedShownTurns(
                        current: shownTurns.wrappedValue, allTurns: ChatTurns.split(transcript.entries), jumpingTo: id
                    )
                }
            }
            try? await Task.sleep(for: .milliseconds(100))
        }
        return false
    }

    func showTopBars() {
        controller?.showTopBars()
    }

    func updateLatest(prompt: String?, full: String?, turnId: EntryId?) {
        if latestPrompt != prompt { latestPrompt = prompt }
        if latestPromptFull != full { latestPromptFull = full }
        if latestTurnId != turnId { latestTurnId = turnId }
    }

    /// A prompt's plain text as pinned, a brief's goal alone, and whole.
    nonisolated static func prompt(_ text: String, brief: Bool) -> (pinned: String, full: String) {
        let full = String(InlineMarkdown.plainSized(PastedEnvelope.unwrap(text)).characters)
        guard brief else { return (full, full) }
        return (String(InlineMarkdown.plainSized(BriefOutline(text).goal).characters), full)
    }

    func scrollToBottom(animated: Bool) {
        controller?.scrollToBottom(animated: animated)
    }

    func scrollToPrompt(_ turnId: EntryId, animated: Bool = true) {
        controller?.scrollToPrompt(turnId, animated: animated)
    }
}
