#if canImport(GhosttyVt)
import Foundation
import GhosttyVt

/// Selection through libghostty-vt's own: the terminal keeps it as tracked
/// references, so it moves with the text as output scrolls it, and the
/// render state reports each row's selected columns.
extension TermEmulator {
    /// The terminal's selection, in screen rows; nil when there is none.
    public var selection: TermScreenSelection? { lock.withLock { selectionLocked() } }

    func selectionLocked() -> TermScreenSelection? {
        guard let current = value(GHOSTTY_TERMINAL_DATA_SELECTION, as: GhosttySelection.self),
              let start = screenPoint(current.start), let end = screenPoint(current.end)
        else { return nil }
        return TermScreenSelection(start: start, end: end)
    }

    /// Selects from `selection.start` to `selection.end` inclusive, or
    /// clears the selection with nil.
    public func select(_ selection: TermScreenSelection?) {
        lock.withLock {
            guard let selection, let start = gridRef(selection.start), let end = gridRef(selection.end) else {
                ghostty_terminal_set(terminal, GHOSTTY_TERMINAL_OPT_SELECTION, nil)
                return
            }
            var chosen = GhosttySelection()
            chosen.size = MemoryLayout<GhosttySelection>.stride
            chosen.start = start
            chosen.end = end
            ghostty_terminal_set(terminal, GHOSTTY_TERMINAL_OPT_SELECTION, &chosen)
        }
    }

    /// The word at `point` by Ghostty's rules, without selecting it; nil on
    /// blank cells.
    public func word(at point: TermScreenPoint) -> TermScreenSelection? {
        lock.withLock {
            guard let ref = gridRef(point) else { return nil }
            var options = GhosttyTerminalSelectWordOptions()
            options.size = MemoryLayout<GhosttyTerminalSelectWordOptions>.stride
            options.ref = ref
            var word = GhosttySelection()
            word.size = MemoryLayout<GhosttySelection>.stride
            guard ghostty_terminal_select_word(terminal, &options, &word) == GHOSTTY_SUCCESS,
                  let start = screenPoint(word.start), let end = screenPoint(word.end)
            else { return nil }
            return TermScreenSelection(start: start, end: end)
        }
    }

    /// Everything there is to select, history included.
    public func everything() -> TermScreenSelection? {
        lock.withLock {
            var all = GhosttySelection()
            all.size = MemoryLayout<GhosttySelection>.stride
            guard ghostty_terminal_select_all(terminal, &all) == GHOSTTY_SUCCESS,
                  let start = screenPoint(all.start), let end = screenPoint(all.end)
            else { return nil }
            return TermScreenSelection(start: start, end: end)
        }
    }

    /// The text of `selection`, or of the terminal's own selection with nil:
    /// soft-wrapped lines joined, trailing blanks trimmed, as Copy wants.
    public func text(_ selection: TermScreenSelection? = nil) -> String? {
        lock.withLock {
            var options = GhosttyTerminalSelectionFormatOptions()
            options.size = MemoryLayout<GhosttyTerminalSelectionFormatOptions>.stride
            options.emit = GHOSTTY_FORMATTER_FORMAT_PLAIN
            options.unwrap = true
            options.trim = true
            var chosen = GhosttySelection()
            chosen.size = MemoryLayout<GhosttySelection>.stride
            if let selection {
                guard let start = gridRef(selection.start), let end = gridRef(selection.end) else { return nil }
                chosen.start = start
                chosen.end = end
            }
            var bytes: UnsafeMutablePointer<UInt8>?
            var length = 0
            let result = withUnsafePointer(to: &chosen) { pointer in
                options.selection = selection == nil ? nil : pointer
                return ghostty_terminal_selection_format_alloc(terminal, nil, options, &bytes, &length)
            }
            defer { ghostty_free(nil, bytes, length) }
            guard result == GHOSTTY_SUCCESS else { return nil }
            guard let bytes, length > 0 else { return "" }
            return String(decoding: UnsafeBufferPointer(start: bytes, count: length), as: UTF8.self)
        }
    }
}
#endif
