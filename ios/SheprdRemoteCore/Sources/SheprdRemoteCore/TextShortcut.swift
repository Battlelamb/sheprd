import Foundation

/// A saved prompt the composer's `+` menu offers, such as asking the agent
/// to carry on. Every paired computer keeps the list too, so the phone, the
/// iPad, and Sheprd on the desktop share one (`TextShortcuts`,
/// `crates/sheprd-remote-control/src/control/shortcuts.rs`).
public struct TextShortcut: Codable, Hashable, Identifiable, Sendable {
    /// The longest title a computer keeps, in Unicode scalars, as Rust
    /// counts characters.
    public static let maxTitle = 60
    /// The longest text a computer keeps, in Unicode scalars.
    public static let maxText = 4_000
    /// The longest id a computer keeps; this phone's are UUIDs.
    public static let maxID = 64

    /// Stable across edits: ASCII letters, digits, `-`, and `_`. Shortcuts
    /// saved before they synced have UUID ids, which fit.
    public var id: String
    /// What the menu shows.
    public var title: String
    /// What the chat gets.
    public var text: String
    /// How many times the shortcut has been used; higher counts list first
    /// under `ShortcutSort.mostUsed`.
    public var uses: UInt64
    /// Pinned shortcuts always stay at the top, whatever the sort order.
    public var pinned: Bool

    public init(id: String = UUID().uuidString, title: String, text: String, uses: UInt64 = 0, pinned: Bool = false) {
        self.id = id
        self.title = title
        self.text = text
        self.uses = uses
        self.pinned = pinned
    }

    enum CodingKeys: String, CodingKey { case id, title, text, uses, pinned }

    public init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        id = try c.decode(String.self, forKey: .id)
        // A computer may leave a blank title out.
        title = try c.decodeIfPresent(String.self, forKey: .title) ?? ""
        text = try c.decode(String.self, forKey: .text)
        uses = try c.decodeIfPresent(UInt64.self, forKey: .uses) ?? 0
        pinned = try c.decodeIfPresent(Bool.self, forKey: .pinned) ?? false
    }

    public func encode(to encoder: Encoder) throws {
        var c = encoder.container(keyedBy: CodingKeys.self)
        try c.encode(id, forKey: .id)
        try c.encode(title, forKey: .title)
        try c.encode(text, forKey: .text)
        if uses > 0 { try c.encode(uses, forKey: .uses) }
        if pinned { try c.encode(pinned, forKey: .pinned) }
    }

    /// The title, or the start of the text when the title is blank.
    public var label: String {
        let trimmed = title.trimmingCharacters(in: .whitespacesAndNewlines)
        if !trimmed.isEmpty { return trimmed }
        let line = text.trimmingCharacters(in: .whitespacesAndNewlines).prefix { !$0.isNewline }
        return line.count > 40 ? String(line.prefix(40)) + "…" : String(line)
    }

    /// Worth saving: there is text to send once a computer tidies it, and
    /// none of it would be cut, so a long prompt is never shortened unseen.
    public var isUsable: Bool { bounded != nil && !isTooLong }

    /// The text runs past what a computer keeps (`maxText`, in Unicode
    /// scalars as the daemon counts them).
    public var isTooLong: Bool { textLength > Self.maxText }

    /// The text's length as the limit counts it.
    public var textLength: Int { text.unicodeScalars.count }

    /// The shortcut as a computer keeps it, or `nil` when it would drop it:
    /// a one-line title of single spaces, text without control characters
    /// other than newlines and tabs, each cut to its bound. These are the
    /// daemon's rules (`tidied`), counted in Unicode scalars as Rust counts
    /// `char`s, so this phone never offers what the daemon would change.
    public var bounded: TextShortcut? {
        guard Self.isPlainID(id) else { return nil }
        let kept = text.unicodeScalars.lazy.filter { !$0.isControl || $0 == "\n" || $0 == "\t" }
        let text = String(String.UnicodeScalarView(kept.prefix(Self.maxText)))
        guard !text.unicodeScalars.allSatisfy(\.properties.isWhitespace) else { return nil }
        let words = title.unicodeScalars
            .split { $0.properties.isWhitespace }
            .filter { !$0.contains(where: \.isControl) }
            .map { String(String.UnicodeScalarView($0)) }
            .joined(separator: " ")
        var cut = String.UnicodeScalarView(words.unicodeScalars.prefix(Self.maxTitle))
        while cut.last?.properties.isWhitespace == true { cut.removeLast() }
        return TextShortcut(id: id, title: String(cut), text: text, uses: uses, pinned: pinned)
    }

    static func isPlainID(_ id: String) -> Bool {
        !id.isEmpty && id.unicodeScalars.count <= maxID && id.unicodeScalars.allSatisfy { scalar in
            switch scalar.value {
            case 0x30...0x39, 0x41...0x5A, 0x61...0x7A, 0x2D, 0x5F: true
            default: false
            }
        }
    }

    /// Built-in starter shortcuts seeded on a new install and offered by
    /// "Add Defaults" in Settings. IDs match the desktop/daemon defaults so
    /// adding defaults never duplicates an existing shortcut.
    public static let reviewAgent = TextShortcut(
        id: "sheprd-default-review-agent",
        title: "Review agent",
        text: "Create a Sheprd tab and trigger a new ACP agent I can steer, sending a prompt to read and follow review.md from Sheprd's prompts folder ($XDG_CONFIG_HOME/sheprd/prompts, ~/.config/sheprd/prompts, or %APPDATA%\\sheprd\\prompts on Windows) to review the code produced so far in this worktree."
    )

    public static let securityReview = TextShortcut(
        id: "sheprd-default-security-review",
        title: "Security review",
        text: "Create a Sheprd tab and trigger a new ACP agent I can steer, sending a prompt to read and follow security-review.md from Sheprd's prompts folder ($XDG_CONFIG_HOME/sheprd/prompts, ~/.config/sheprd/prompts, or %APPDATA%\\sheprd\\prompts on Windows) to review the code produced so far in this worktree."
    )

    public static let proceed = TextShortcut(
        id: "6F1C2B0E-3A4D-4E5F-8A9B-0C1D2E3F4A5B",
        title: "Proceed",
        text: "Proceed with anything that is left to do."
    )

    public static let interactiveExplainer = TextShortcut(
        id: "sheprd-default-interactive-explainer",
        title: "Interactive explainer",
        text: "Build a small interactive HTML explainer in a Sheprd browser tab so I can step through how this works, toggle cases, and annotate anything I want changed."
    )

    public static let trackInSidebar = TextShortcut(
        id: "sheprd-default-track-in-sidebar",
        title: "Track in sidebar",
        text: "Add a live checklist panel in the Sheprd right sidebar to track progress, key findings, and one-click next-step buttons as we work."
    )

    public static let newWorktreeAgent = TextShortcut(
        id: "sheprd-default-new-worktree-agent",
        title: "New worktree agent",
        text: "Create a new Git worktree in Sheprd and start a steerable ACP agent there to work on this in parallel without touching my current checkout."
    )

    public static let saveToMemory = TextShortcut(
        id: "sheprd-default-save-to-memory",
        title: "Save to memory",
        text: "Save the key decisions, gotchas, and useful commands from this session to Sheprd's shared repository memory so future agents across worktrees can reuse them."
    )

    public static let createAutomation = TextShortcut(
        id: "sheprd-default-create-automation",
        title: "Create automation",
        text: "Write a Sheprd Luau automation script for this workflow, validate its plan with sheprd-automate check, and open it in Sheprd for my approval."
    )

    public static let prAndCi = TextShortcut(
        id: "sheprd-default-pr-and-ci",
        title: "PR & CI status",
        text: "Check my branch's pull request, CI checks, and review comments via Sheprd, summarize what needs attention, and put action buttons in the right sidebar."
    )

    public static let testInVm = TextShortcut(
        id: "sheprd-default-test-in-vm",
        title: "Test in VM",
        text: "Reserve an available Sheprd virtual machine, run our build and tests inside it, and release the VM when finished."
    )

    public static let defaults = [
        reviewAgent,
        securityReview,
        proceed,
        interactiveExplainer,
        trackInSidebar,
        newWorktreeAgent,
        saveToMemory,
        createAutomation,
        prAndCi,
        testInVm,
    ]
}

extension Unicode.Scalar {
    /// Rust's `char::is_control`: general category Cc.
    var isControl: Bool { properties.generalCategory == .control }
}
