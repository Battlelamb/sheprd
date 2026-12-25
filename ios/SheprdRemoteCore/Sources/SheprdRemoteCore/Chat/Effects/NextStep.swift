import Foundation

/// A `::next` line of an agent's reply: a message the agent suggests the
/// person send next, which the chat offers as a button above the composer
/// (`sheprd-chat-protocol` `next_step` on the computer). The line itself
/// never shows, nor is it read aloud.
public struct NextDirective: Hashable, Sendable {
    /// The most characters, as Unicode scalars the way Rust counts them, a
    /// suggestion may have; a longer one is dropped, never cut.
    public static let maxLength = 200
    /// The most suggestions a reply offers: its first ones, best first.
    public static let maxOffered = 3

    /// Adds `text`, a `::next` line's, to the suggestions `offered` so far:
    /// in the order written, without exact duplicates, the first
    /// `maxOffered` only.
    public static func offer(_ text: String?, to offered: inout [String]) {
        guard let text, offered.count < maxOffered, !offered.contains(text) else { return }
        offered.append(text)
    }

    /// What it suggests: `nil` for a `::next` with no text, or one too long.
    public var text: String?

    /// The directive `line` is: `::next`, then at least one space or tab
    /// and the suggestion, indented by three spaces at most.
    public init?(line: String) {
        guard let trimmed = directive(line), trimmed.hasPrefix("::next") else { return nil }
        let rest = trimmed.dropFirst("::next".count)
        guard rest.isEmpty || rest.first == " " || rest.first == "\t" else { return nil }
        let words = rest.trimmingCharacters(in: .whitespaces)
        text = words.isEmpty || words.unicodeScalars.count > Self.maxLength ? nil : words
    }
}

extension AgentMessage {
    /// The suggestions `text`'s `::next` lines offer, without parsing its
    /// Markdown: those with text, outside code, in order, without
    /// duplicates, at most `NextDirective.maxOffered`, the best first.
    /// Agrees with `parse(_:).nextSteps`.
    public static func nextSteps(in text: String) -> [String] {
        guard text.contains("::next") else { return [] }
        var fence: OpenFence?
        var next: [String] = []
        for raw in text.split(separator: "\n", omittingEmptySubsequences: false) {
            let line = raw.hasSuffix("\r") ? String(raw.dropLast()) : String(raw)
            if let open = fence {
                if open.closes(line) { fence = nil }
            } else if let open = OpenFence(opening: line) {
                fence = open
            } else if let directive = NextDirective(line: line) {
                NextDirective.offer(directive.text, to: &next)
            }
        }
        return next
    }

    /// Whether `text` ends with a question (`NextStep.Question`), skipping
    /// code fences, including one opened beside a bubble's name. Agrees with
    /// `next_steps::asks` on the computer.
    public static func asks(_ text: String) -> Bool {
        guard text.contains("?") || text.contains("\u{FF1F}") else { return false }
        var fence: OpenFence?
        var question = NextStep.Question()
        for raw in text.split(separator: "\n", omittingEmptySubsequences: false) {
            let line = raw.hasSuffix("\r") ? String(raw.dropLast()) : String(raw)
            if let open = fence {
                if open.closes(line) { fence = nil }
                question.code()
                continue
            }
            fence = OpenFence(opening: line)
            if fence == nil, case let .bubble(_, rest, closed)? = ChatDirective(line: line), !closed {
                fence = OpenFence(opening: rest)
            }
            if fence != nil {
                question.code()
            } else {
                question.line(line)
            }
        }
        return question.asks
    }
}

/// When a chat offers its agent's suggested next messages (`::next`) as
/// buttons above the composer.
public enum NextStep {
    /// What a reply offers when it suggests nothing itself and ends with a
    /// question (`next_step::YES` on the computer).
    public static let yes = "Yes"

    /// Closing marks that may follow a question's mark at a line's end.
    private static let closers: Set<Character> = ["*", "_", ")", "\"", "'", "\u{201D}", "\u{2019}", "\u{BB}"]

    /// How `text`, one line of prose, bears on whether a reply ends with a
    /// question (`next_step::question` on the computer): `true` when its
    /// last mark is `?` or `？`, perhaps inside emphasis, parentheses or
    /// quotes, `false` for other prose, and `nil` for a blank line or one
    /// starting with `::`, which leave the answer to the lines before.
    static func question(_ text: String) -> Bool? {
        let trimmed = text.trimmingCharacters(in: .whitespaces)
        let unindented = text.drop { $0 == " " }
        if trimmed.isEmpty || (text.count - unindented.count <= 3 && unindented.hasPrefix("::")) { return nil }
        var end = Substring(trimmed)
        while let last = end.last, last.isWhitespace || closers.contains(last) { end = end.dropLast() }
        return end.last == "?" || end.last == "\u{FF1F}"
    }

    /// Reads a reply line by line to tell whether it ends with a question
    /// (`next_step::Question` on the computer): its last line of prose asks
    /// one, and no code or interaction block follows. A bubble's text counts
    /// as prose, without its `:::`. The reader skips code fences itself and
    /// gives each of their lines to `code()`; `line(_:)` also tells indented
    /// code (four columns after a blank line) from prose.
    struct Question {
        private(set) var asks = false
        private var blank = true
        private var indented = false
        private var form = false

        mutating func line(_ line: String) {
            if line.trimmingCharacters(in: .whitespaces).isEmpty {
                blank = true
                return
            }
            if !form, blank || indented, Self.columns(line) >= 4 {
                code()
                indented = true
                return
            }
            blank = false
            indented = false
            if form {
                form = !ChatDirective.closes(line)
                return
            }
            let answer: Bool?
            switch ChatDirective(line: line) {
            case .interaction?:
                form = true
                answer = false
            case let .bubble(_, text, _)?:
                answer = NextStep.question(text)
            case .some:
                answer = nil
            case .none:
                answer = NextStep.question(ChatDirective.bubbleEnd(line) ?? line)
            }
            if let answer { asks = answer }
        }

        mutating func code() {
            asks = false
            blank = false
            indented = false
        }

        /// How far `line` is indented, a tab reaching the next multiple of four.
        private static func columns(_ line: String) -> Int {
            var width = 0
            for character in line {
                if character == " " {
                    width += 1
                } else if character == "\t" {
                    width += 4 - width % 4
                } else {
                    break
                }
            }
            return width
        }
    }

    public struct Recommendations: Codable, Hashable, Sendable {
        public struct Hint: Codable, Hashable, Sendable {
            public let key: String
            public let label: String
            public let shortcut: String?
        }
        public let hints: [Hint]
        public let passed: Bool

        func merge(_ agent: [String], hidden: Set<String>, shortcuts: [TextShortcut]) -> [String] {
            var result: [String] = []
            for hint in hints where !hidden.contains(hint.key) {
                let shortcut = hint.shortcut.flatMap { name in
                    shortcuts.first { $0.title.caseInsensitiveCompare(name) == .orderedSame }
                }
                NextDirective.offer(shortcut.map { "shortcut:\($0.id)" } ?? hint.label, to: &result)
            }
            for step in agent {
                guard let chip = Suggestion(text: step, shortcuts: shortcuts) else { continue }
                let label = chip.label.lowercased()
                if passed && label == "fix ci" { continue }
                if hints.contains(where: { $0.label.lowercased() == label || $0.shortcut?.lowercased() == label }) { continue }
                if result.contains(where: { Suggestion(text: $0, shortcuts: shortcuts)?.text == chip.text }) { continue }
                NextDirective.offer(step, to: &result)
            }
            return result
        }
    }

    /// The suggestions the chat offers, best first and never empty, and
    /// the agent message they came with, which dismissing them is
    /// remembered by.
    public struct Offer: Hashable, Sendable {
        public var entry: EntryId
        public var texts: [String]
        /// The reply suggests nothing and ends with a question, so the main
        /// suggestion is the answer `NextStep.yes`, shown with a thumbs-up.
        public var asks: Bool

        public init(entry: EntryId, texts: [String], asks: Bool = false) {
            self.entry = entry
            self.texts = texts
            self.asks = asks
        }

        /// The main suggestion.
        public var text: String { texts.first ?? "" }

        /// The suggestions as the chat offers them, with `shortcuts`, the
        /// person's text shortcuts, resolving those that name one
        /// (`shortcut:ID`): best first, without any naming a shortcut
        /// `shortcuts` lacks, so possibly empty.
        public func suggestions(shortcuts: [TextShortcut]) -> [Suggestion] {
            texts.compactMap { Suggestion(text: $0, shortcuts: shortcuts) }
        }
    }

    /// Keep the remaining rows available while composing from this reply.
    public struct Draft: Sendable {
        public let entry: EntryId
        public private(set) var hintKeys: Set<String> = []
        private var picked: [String] = []
        public private(set) var text = ""

        public init(entry: EntryId) { self.entry = entry }

        public mutating func add(_ choices: [Suggestion], live: Recommendations? = nil) {
            if let live { hintKeys.formUnion(live.hints.map(\.key)) }
            for choice in choices where !picked.contains(choice.text) {
                picked.append(choice.text)
            }
            text = picked.joined(separator: "\n")
        }

        public func remaining(in offer: Offer, shortcuts: [TextShortcut]) -> [Suggestion] {
            guard entry == offer.entry else { return [] }
            return offer.suggestions(shortcuts: shortcuts).filter { !picked.contains($0.text) }
        }
    }

    /// One suggestion as a button offers it: words to send as written, or
    /// one of the person's text shortcuts, shown by its label and sending
    /// its whole text.
    public struct Suggestion: Hashable, Identifiable, Sendable {
        /// The `::next` line's text, unique within its offer.
        public var id: String
        /// What the button shows.
        public var label: String
        /// What the button sends.
        public var text: String
        /// The id of the shortcut it sends, whose use sending it records.
        public var shortcut: String?

        /// `text` as a button offers it: a `shortcut:ID` naming one of
        /// `shortcuts` as that shortcut, one naming none as `nil`, and any
        /// other text as itself.
        public init?(text: String, shortcuts: [TextShortcut]) {
            id = text
            guard let named = ShortcutHint.shortcutID(in: text) else {
                label = text
                self.text = text
                shortcut = nil
                return
            }
            guard let found = shortcuts.first(where: { $0.id == named }) else { return nil }
            label = found.label
            self.text = found.text
            shortcut = found.id
        }
    }

    /// The suggestions `transcript` offers: the last agent message's, when
    /// nothing was said after it, the turn is over with nothing waiting on
    /// the person, and it is not the one `dismissed`. A reply that suggests
    /// nothing and ends with a question offers `yes`, ahead of `live`'s.
    public static func offer(
        in transcript: Transcript, dismissed: EntryId? = nil, live: Recommendations? = nil,
        hidden: Set<String> = [], shortcuts: [TextShortcut] = []
    ) -> Offer? {
        guard transcript.status == .idle, transcript.turn == nil, !transcript.readOnly,
              transcript.permissions.isEmpty, transcript.queued.isEmpty
        else { return nil }
        for entry in transcript.entries.reversed() {
            switch entry.kind {
            case .user, .image(author: .user, _, _):
                return nil
            case let .agent(text):
                let agent = entry.id == dismissed ? [] : AgentMessage.nextSteps(in: text)
                let asks = agent.isEmpty && entry.id != dismissed && AgentMessage.asks(text)
                var next: [String] = asks ? [yes] : []
                for step in live?.merge(agent, hidden: hidden, shortcuts: shortcuts) ?? agent {
                    NextDirective.offer(step, to: &next)
                }
                guard !next.isEmpty else { return nil }
                return Offer(entry: entry.id, texts: next, asks: asks)
            case .thought, .image, .tool, .turn, .notice:
                continue
            }
        }
        return nil
    }
}
