import Foundation

/// How text shortcuts are ordered below any pinned shortcuts.
public enum ShortcutSort: String, Codable, Hashable, CaseIterable, Sendable {
    /// Most used first; recent use breaks ties.
    case mostUsed = "most_used"
    /// Kept in the person's own order.
    case manual = "manual"
}

/// The text shortcuts, with pinned shortcuts at the top and the rest ordered
/// by `sort`, and when they were last edited: what this phone keeps, and the
/// body and answer of `GET`/`PUT /api/v2/shortcuts`. The latest edit wins,
/// whole.
public struct TextShortcuts: Codable, Hashable, Sendable {
    /// The most shortcuts a computer keeps.
    public static let maxCount = 64

    public var shortcuts: [TextShortcut]
    /// Milliseconds since the Unix epoch; 0 for a list never edited.
    public var updatedMs: UInt64
    /// How shortcuts are ordered within pinned and unpinned groups.
    public var sort: ShortcutSort

    /// `shortcuts` within a computer's bounds: each tidied, none it would
    /// drop or whose id repeats, at most `maxCount` of them, with pinned
    /// shortcuts first and each group ordered according to `sort`.
    public init(bounding shortcuts: some Sequence<TextShortcut>, sort: ShortcutSort = .mostUsed, updatedMs: UInt64) {
        var kept: [TextShortcut] = []
        var ids: Set<String> = []
        for shortcut in shortcuts {
            guard kept.count < Self.maxCount else { break }
            guard let shortcut = shortcut.bounded, ids.insert(shortcut.id).inserted else { continue }
            kept.append(shortcut)
        }
        Self.sortInPlace(&kept, by: sort)
        self.shortcuts = kept
        self.updatedMs = updatedMs
        self.sort = sort
    }

    private static func sortInPlace(_ shortcuts: inout [TextShortcut], by sort: ShortcutSort) {
        switch sort {
        case .mostUsed:
            shortcuts.sort {
                if $0.pinned != $1.pinned { return $0.pinned }
                return $0.uses > $1.uses
            }
        case .manual:
            shortcuts.sort { $0.pinned && !$1.pinned }
        }
    }

    /// Whether `self` and `other` hold the same shortcuts and sort mode,
    /// ignoring `updatedMs`.
    public func sameContent(as other: TextShortcuts) -> Bool {
        sort == other.sort && shortcuts == other.shortcuts
    }

    /// Whether this list carries metadata (`uses`, `pinned`, or non-default
    /// `sort`) that an older daemon would drop when round-tripping JSON.
    public var hasMetadata: Bool {
        sort != .mostUsed || shortcuts.contains { $0.uses > 0 || $0.pinned }
    }

    /// `shortcuts` after recording one use of the shortcut whose id is `id`:
    /// its use count rises by one. Under `.mostUsed`, it moves ahead of
    /// shortcuts in the same pin group used no more often (recent use breaks
    /// ties); under `.manual`, order is preserved. Returns `nil` when no
    /// shortcut has `id`, or it is reserved (`TextShortcut.isReserved`).
    public static func recordingUse(
        of id: String,
        in shortcuts: [TextShortcut],
        sort: ShortcutSort = .mostUsed
    ) -> [TextShortcut]? {
        guard let index = shortcuts.firstIndex(where: { $0.id == id }), !shortcuts[index].isReserved else { return nil }
        var next = shortcuts
        switch sort {
        case .manual:
            let (incremented, overflow) = next[index].uses.addingReportingOverflow(1)
            next[index].uses = overflow ? .max : incremented
            sortInPlace(&next, by: sort)
        case .mostUsed:
            var used = next.remove(at: index)
            let (incremented, overflow) = used.uses.addingReportingOverflow(1)
            used.uses = overflow ? .max : incremented
            let place = next.firstIndex { $0.pinned == used.pinned && $0.uses <= used.uses }
                ?? (used.pinned ? (next.firstIndex { !$0.pinned } ?? next.endIndex) : next.endIndex)
            next.insert(used, at: place)
            sortInPlace(&next, by: sort)
        }
        return next
    }

    /// `shortcuts` with the pinned state of `id` flipped, placed at the top
    /// (pinned) or below pinned shortcuts (unpinned) according to `sort`.
    /// Returns `nil` when no shortcut has `id`, or it is reserved.
    public static func togglingPin(
        of id: String,
        in shortcuts: [TextShortcut],
        sort: ShortcutSort = .mostUsed
    ) -> [TextShortcut]? {
        guard let index = shortcuts.firstIndex(where: { $0.id == id }), !shortcuts[index].isReserved else { return nil }
        var next = shortcuts
        var item = next.remove(at: index)
        item.pinned.toggle()
        let boundary = next.firstIndex { !$0.pinned } ?? next.endIndex
        next.insert(item, at: boundary)
        sortInPlace(&next, by: sort)
        return next
    }

    /// Whether `remote` holds the same shortcuts and sort as `local`, or the
    /// same entries in the same order with `uses`, `pinned`, and `sort`
    /// stripped by an older daemon that does not keep them yet.
    public static func sameOrStripped(_ remote: TextShortcuts, _ local: TextShortcuts) -> Bool {
        if remote.sameContent(as: local) { return true }
        return !remote.hasMetadata
            && remote.shortcuts.count == local.shortcuts.count
            && zip(remote.shortcuts, local.shortcuts).allSatisfy { $0.id == $1.id && $0.title == $1.title && $0.text == $1.text }
    }

    enum CodingKeys: String, CodingKey {
        case shortcuts
        case updatedMs = "updated_ms"
        case sort
    }

    public init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        shortcuts = try c.decode([TextShortcut].self, forKey: .shortcuts)
        updatedMs = try c.decode(UInt64.self, forKey: .updatedMs)
        sort = try c.decodeIfPresent(ShortcutSort.self, forKey: .sort) ?? .mostUsed
    }

    public func encode(to encoder: Encoder) throws {
        var c = encoder.container(keyedBy: CodingKeys.self)
        try c.encode(shortcuts, forKey: .shortcuts)
        try c.encode(updatedMs, forKey: .updatedMs)
        if sort != .mostUsed { try c.encode(sort, forKey: .sort) }
    }

    /// Itself within bounds, as a computer's copy is kept.
    public var bounded: TextShortcuts { TextShortcuts(bounding: shortcuts, sort: sort, updatedMs: updatedMs) }

    /// What a new install starts with: never edited, so a list edited
    /// anywhere replaces it.
    public static let defaults = TextShortcuts(bounding: TextShortcut.defaults, updatedMs: 0)

    /// Built-in starter shortcuts whose id is not already in `shortcuts`.
    public static func missingDefaults(in shortcuts: [TextShortcut]) -> [TextShortcut] {
        let existing = Set(shortcuts.map(\.id))
        return TextShortcut.defaults.filter { !existing.contains($0.id) }
    }

    /// `shortcuts` with any missing built-in starter shortcuts appended, keeping
    /// existing entries (including uses, pins, and reserved entries) intact and
    /// stopping at `maxCount`.
    public static func addingDefaults(to shortcuts: [TextShortcut]) -> [TextShortcut] {
        var next = shortcuts
        for item in missingDefaults(in: shortcuts) {
            guard next.count < Self.maxCount else { break }
            next.append(item)
        }
        return next
    }

    /// The saved list. `legacy` is a list saved before shortcuts synced,
    /// with no edit time: a non-empty one counts as edited at `now`, so it
    /// outlasts a computer that never had shortcuts but not a later edit
    /// anywhere. Unreadable data starts from the defaults rather than
    /// empty. A saved time too far ahead of `now` (`ShortcutSync.isPlausible`)
    /// counts as edited now, so later edits still win. `migrated` says the
    /// result is new and should be saved.
    public static func load(_ data: Data?, legacy: Data?, now: UInt64) -> (shortcuts: TextShortcuts, migrated: Bool) {
        if let data, var saved = try? JSONDecoder().decode(TextShortcuts.self, from: data) {
            guard ShortcutSync.isPlausible(saved.updatedMs, now: now) else {
                saved.updatedMs = now
                return (saved.bounded, true)
            }
            return (saved.bounded, false)
        }
        guard let legacy else { return (defaults, false) }
        guard let saved = try? JSONDecoder().decode([TextShortcut].self, from: legacy) else { return (defaults, true) }
        return (TextShortcuts(bounding: saved, updatedMs: saved.isEmpty ? 0 : now), true)
    }

    public func save() throws -> Data {
        try JSONEncoder().encode(self)
    }
}
