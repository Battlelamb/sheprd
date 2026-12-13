import Foundation

/// Multi-device drafts: what the person typed in a chat's composer and has
/// not sent, shared by every client of the chat, so a message begun on one
/// device is finished on another: `sheprd_chat_protocol::Draft`. A program
/// that keeps drafts starts with an empty one from the nil editor; empty
/// text is no draft.
public struct Draft: Codable, Hashable, Sendable {
    public var text: String
    /// The composer that wrote it, chosen at random by each composer, so
    /// it knows its own edits when they come back.
    public var editor: UUID

    /// The longest draft a program takes, in UTF-8 bytes: its
    /// `MAX_PROMPT_SIZE`.
    public static let maxBytes = 256 * 1024

    /// The editor of a program's first, empty draft.
    public static let noEditor = UUID(uuid: (0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0))

    public init(text: String = "", editor: UUID = Draft.noEditor) {
        self.text = text
        self.editor = editor
    }

    /// Whether a program takes `text` as a draft.
    public static func fits(_ text: String) -> Bool { text.utf8.count <= maxBytes }
}

/// One composer's side of the shared draft (`DraftSync` in Rust, which the
/// desktop runs): which of the program's drafts it shows, and which of its
/// own edits the program has yet to hear.
///
/// The composer names the text it opened with in `restored`, reports the
/// program's draft with `observe` whenever the transcript may have changed,
/// asks `edited` a moment after typing stops, and reports with `delivered`
/// whether that edit reached the program. A draft another composer wrote
/// replaces the text only while this one has no edit of its own waiting or
/// on its way; otherwise that edit, sent next, wins.
public struct DraftSync: Sendable {
    public let editor: UUID
    /// The text the composer opened with, which another composer's draft
    /// may replace at first sight; words typed since, it may not.
    private var restoredText = ""
    /// The text the program holds as far as this composer knows: what it
    /// last delivered or took; `nil` until it first saw the program's draft.
    public private(set) var synced: String?
    /// The edit on its way to the program, until it is delivered or fails.
    private var sending: String?
    /// The latest edit this composer sent: when it comes back, the program
    /// holds it, whatever this composer took meanwhile.
    private var lastSent: String?
    /// The program's draft as last observed.
    private var seen: Draft?

    public init(editor: UUID = UUID()) {
        self.editor = editor
    }

    /// Submission emptied the field locally. Only acceptance may clear the
    /// corresponding shared draft. Typing again still starts a new draft.
    public init(afterSubmitting snapshot: Draft?) {
        editor = UUID()
        seen = snapshot
        synced = ""
    }

    /// The text the composer opened with, such as a draft kept on this
    /// phone; ignored once the program's draft was seen.
    public mutating func restored(_ text: String) {
        if seen == nil, synced == nil { restoredText = text }
    }

    /// Takes the program's draft, `nil` from a program that keeps none,
    /// while the composer holds `typed`; returns the text the composer
    /// should hold instead, when it should change.
    public mutating func observe(_ draft: Draft?, typed: String) -> String? {
        if seen == draft { return nil }
        guard let draft else {
            seen = nil
            return nil
        }
        if draft.editor == editor {
            seen = draft
            return cameBack(draft, typed: typed)
        }
        // A program's first draft, empty: nothing to take, and whatever is
        // typed here is sent next, even into a program that just restarted.
        if draft.editor == Draft.noEditor {
            seen = draft
            synced = draft.text
            return nil
        }
        // An edit on its way lands after this draft, or this draft after it;
        // which, the program says once the edit arrives. Until then the
        // draft stays unseen, to be weighed again.
        if sending != nil { return nil }
        seen = draft
        // At first sight another composer's draft, even cleared, is newer
        // than the text this one opened with, but not than words typed
        // since; later, only while nothing waits to be sent.
        let take = synced.map { $0 == typed } ?? (typed == restoredText)
        guard take else { return nil }
        synced = draft.text
        return draft.text == typed ? nil : draft.text
    }

    /// This composer's own edit, back from the program. An older one changes
    /// nothing; the latest means the program holds it, so a draft taken from
    /// another composer in the meantime gives way to it.
    private mutating func cameBack(_ draft: Draft, typed: String) -> String? {
        guard lastSent == draft.text else { return nil }
        if sending == draft.text { sending = nil }
        let unsent = sending != nil || synced != typed
        synced = draft.text
        return unsent || draft.text == typed ? nil : draft.text
    }

    /// The command that tells the program the composer now holds `typed`,
    /// when it does not know yet; `nil` also while the program keeps no
    /// drafts or the text is too long to share.
    public mutating func edited(_ typed: String) -> ChatCommand? {
        guard seen != nil else { return nil }
        let known = sending ?? synced
        guard known != typed, known != nil || !typed.isEmpty, Draft.fits(typed) else { return nil }
        sending = typed
        lastSent = typed
        return .setDraft(text: typed, editor: editor)
    }

    /// Whether the edit of `text` reached the program. One that did not is
    /// sent again with the next edit or draft seen.
    public mutating func delivered(_ text: String, reached: Bool) {
        if sending == text { sending = nil }
        if reached { synced = text }
    }
}
