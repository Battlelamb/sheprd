import Foundation

/// Why an emulator could not be made.
public enum TermEmulatorError: Error, Equatable, Sendable {
    /// This build has no libghostty-vt: run `ios/tools/build-ghostty-vt.sh`.
    case unavailable
    /// libghostty-vt refused, with its result code.
    case failed(Int32)
}

#if canImport(GhosttyVt)
import GhosttyVt

/// A real terminal emulator on the phone, upstream Ghostty's libghostty-vt,
/// fed the pane's own output (docs/ios-terminal-ghostty-spike.md, step 2).
/// It owns the terminal and its render state; `TermMetalView` draws what
/// `frame()` hands it.
///
/// Thread-safe: bytes go in from any thread, usually a background task
/// reading a `TermStreamEvent` stream, while the display link takes frames
/// on the main thread. One lock guards both; writes are cut into chunks so
/// a flood never holds a frame back for long.
///
/// Queries in the output (device attributes, cursor reports) get no reply
/// here: the computer's own terminal already answers them, and a second
/// answer would reach the program as typed input.
public final class TermEmulator: @unchecked Sendable {
    public static let isAvailable = true

    /// The most bytes parsed under one hold of the lock.
    static let chunk = 16 * 1024
    /// How long a program may hold the screen with synchronized output.
    static let holdLimit: TimeInterval = 1

    let lock = NSLock()
    let terminal: GhosttyTerminal
    let render: GhosttyRenderState
    let rowIterator: GhosttyRenderStateRowIterator
    let rowCells: GhosttyRenderStateRowCells
    /// When a synchronized-output hold began; nil while none is on.
    var heldSince: Date?
    /// The cursor `frame()` last returned: a program can restyle or hide it
    /// alone, which libghostty-vt does not count as a change.
    var framedCursor: TermCursor?
    /// Bumped by every write, so a caller can tell new output came.
    private(set) var generation: UInt64 = 0
    /// Called after output changed the screen, on the writer's thread.
    public var onChange: (@Sendable () -> Void)? {
        get { lock.withLock { changed } }
        set { lock.withLock { changed = newValue } }
    }
    private var changed: (@Sendable () -> Void)?

    /// A terminal `columns` by `rows`, keeping up to `scrollback` lines of
    /// history in at most `scrollbackBytes`, whichever comes first. The
    /// byte cap keeps a pane well under the spike's 30 MB budget; without
    /// it libghostty-vt's own default keeps only about a thousand lines.
    public init(columns: Int, rows: Int, scrollback: Int = 10_000, scrollbackBytes: Int = 16 << 20) throws {
        var terminal: GhosttyTerminal?
        var result = ghostty_terminal_new(nil, &terminal, Self.cells(columns), Self.cells(rows))
        guard result == GHOSTTY_SUCCESS, let terminal else { throw TermEmulatorError.failed(result.rawValue) }
        var render: GhosttyRenderState?
        result = ghostty_render_state_new(nil, &render)
        guard result == GHOSTTY_SUCCESS, let render else {
            ghostty_terminal_free(terminal)
            throw TermEmulatorError.failed(result.rawValue)
        }
        var rowIterator: GhosttyRenderStateRowIterator?
        var rowCells: GhosttyRenderStateRowCells?
        let iterated = ghostty_render_state_row_iterator_new(nil, &rowIterator)
        let celled = ghostty_render_state_row_cells_new(nil, &rowCells)
        guard iterated == GHOSTTY_SUCCESS, celled == GHOSTTY_SUCCESS, let rowIterator, let rowCells else {
            ghostty_render_state_row_iterator_free(rowIterator)
            ghostty_render_state_row_cells_free(rowCells)
            ghostty_render_state_free(render)
            ghostty_terminal_free(terminal)
            throw TermEmulatorError.failed(iterated == GHOSTTY_SUCCESS ? celled.rawValue : iterated.rawValue)
        }
        self.terminal = terminal
        self.render = render
        self.rowIterator = rowIterator
        self.rowCells = rowCells
        var lines = max(0, scrollback)
        ghostty_terminal_set(terminal, GHOSTTY_TERMINAL_OPT_SCROLLBACK_MAX_LINES, &lines)
        var bytes = max(0, scrollbackBytes)
        ghostty_terminal_set(terminal, GHOSTTY_TERMINAL_OPT_SCROLLBACK_MAX_BYTES, &bytes)
        ghostty_terminal_set(terminal, GHOSTTY_TERMINAL_OPT_USERDATA, Unmanaged.passUnretained(self).toOpaque())
        let hold: GhosttyTerminalRenderHoldFn = { _, userdata, held in
            guard let userdata else { return }
            Unmanaged<TermEmulator>.fromOpaque(userdata).takeUnretainedValue().holdChanged(held)
        }
        ghostty_terminal_set(terminal, GHOSTTY_TERMINAL_OPT_RENDER_HOLD, unsafeBitCast(hold, to: UnsafeRawPointer.self))
    }

    deinit {
        ghostty_render_state_row_cells_free(rowCells)
        ghostty_render_state_row_iterator_free(rowIterator)
        ghostty_render_state_free(render)
        ghostty_terminal_free(terminal)
    }

    static func cells(_ count: Int) -> UInt16 { UInt16(clamping: max(1, count)) }

    // MARK: Output

    /// Parses the program's output, in order.
    public func write(_ data: Data) {
        guard !data.isEmpty else { return }
        data.withUnsafeBytes { (buffer: UnsafeRawBufferPointer) in
            guard let base = buffer.bindMemory(to: UInt8.self).baseAddress else { return }
            var start = 0
            while start < buffer.count {
                let length = min(Self.chunk, buffer.count - start)
                lock.withLock { ghostty_terminal_vt_write(terminal, base + start, length) }
                start += length
            }
        }
        notify()
    }

    /// A full reset (RIS): screen, history, modes, and selection.
    public func reset() {
        lock.withLock {
            ghostty_terminal_reset(terminal)
            heldSince = nil
        }
        notify()
    }

    /// Applies one stream event; false once the stream has ended.
    @discardableResult
    public func apply(_ event: TermStreamEvent) -> Bool {
        switch event {
        case let .reset(data):
            // Reset and repaint under one lock, so no frame shows the blank
            // screen or half the paint in between. A paint is one screen's
            // worth, so the lock is not held for long.
            lock.withLock {
                ghostty_terminal_reset(terminal)
                heldSince = nil
                data.withUnsafeBytes { buffer in
                    guard let base = buffer.bindMemory(to: UInt8.self).baseAddress else { return }
                    ghostty_terminal_vt_write(terminal, base, buffer.count)
                }
            }
            notify()
            return true
        case let .bytes(data):
            write(data)
            return true
        case .ended:
            return false
        }
    }

    /// Feeds a pane's stream until it ends or the task is cancelled. Call it
    /// from a background task: parsing never runs on the main thread.
    @concurrent
    public func consume(_ events: AsyncStream<TermStreamEvent>) async {
        for await event in events {
            if Task.isCancelled || !apply(event) { return }
        }
    }

    private func notify() {
        let changed = lock.withLock {
            generation &+= 1
            return self.changed
        }
        changed?()
    }

    /// Called by libghostty-vt inside a write, under the lock: a hold keeps
    /// the frame the program had finished, so none shows half drawn.
    fileprivate func holdChanged(_ held: Bool) {
        if held {
            ghostty_render_state_update(render, terminal)
            heldSince = Date()
        } else {
            heldSince = nil
        }
    }

    /// Whether a synchronized-output hold is still on: `frame()` releases
    /// it after `holdLimit`, so the view must keep asking for frames.
    public var isHolding: Bool { lock.withLock { heldSince != nil } }

    // MARK: Colors

    /// The colors output has when the program names none, or an ANSI one.
    /// What a program set itself (OSC 4, 10, 11, 12) stays.
    public func setTheme(_ theme: TermTheme) {
        lock.withLock {
            func set(_ option: GhosttyTerminalOption, _ hex: UInt32) {
                var color = GhosttyColorRgb(TermRGB(hex: hex))
                ghostty_terminal_set(terminal, option, &color)
            }
            set(GHOSTTY_TERMINAL_OPT_COLOR_FOREGROUND, theme.foreground)
            set(GHOSTTY_TERMINAL_OPT_COLOR_BACKGROUND, theme.background)
            set(GHOSTTY_TERMINAL_OPT_COLOR_CURSOR, theme.cursor)
            // The 16 ANSI colors; the rest of the 256 are the same in every
            // theme.
            var palette = [GhosttyColorRgb](repeating: GhosttyColorRgb(), count: 256)
            let read = palette.withUnsafeMutableBufferPointer {
                ghostty_terminal_get(terminal, GHOSTTY_TERMINAL_DATA_COLOR_PALETTE_DEFAULT, $0.baseAddress)
            }
            guard read == GHOSTTY_SUCCESS else { return }
            for (index, color) in theme.palette.prefix(16).enumerated() { palette[index] = GhosttyColorRgb(TermRGB(hex: color)) }
            _ = palette.withUnsafeBufferPointer {
                ghostty_terminal_set(terminal, GHOSTTY_TERMINAL_OPT_COLOR_PALETTE, $0.baseAddress)
            }
        }
        notify()
    }

    // MARK: Size and scrolling

    public var columns: Int { lock.withLock { Int(value(GHOSTTY_TERMINAL_DATA_COLS, as: UInt16.self) ?? 0) } }
    public var rows: Int { lock.withLock { Int(value(GHOSTTY_TERMINAL_DATA_ROWS, as: UInt16.self) ?? 0) } }

    /// Resizes to the pane's size; `cellWidth` and `cellHeight` (pixels)
    /// answer programs that ask for the window's size.
    public func resize(columns: Int, rows: Int, cellWidth: Int = 0, cellHeight: Int = 0) {
        lock.withLock {
            _ = ghostty_terminal_resize(terminal, Self.cells(columns), Self.cells(rows),
                                        UInt32(clamping: cellWidth), UInt32(clamping: cellHeight))
        }
        notify()
    }

    /// The history and screen, in rows, and where the viewport is.
    public var scrollbar: TermScrollbar { lock.withLock { scrollbarLocked() } }

    /// Where a swipe goes: wheel notches to the computer while the program
    /// is on the alternate screen or asked for mouse reports, else the
    /// phone's own scrollback.
    public var scrollRoute: TermScrollRoute {
        lock.withLock {
            let screen = value(GHOSTTY_TERMINAL_DATA_ACTIVE_SCREEN, as: GhosttyTerminalScreen.self)
            let mouse = value(GHOSTTY_TERMINAL_DATA_MOUSE_TRACKING, as: Bool.self) ?? false
            return TermScrollRoute(alternateScreen: screen == GHOSTTY_TERMINAL_SCREEN_ALTERNATE, mouseTracking: mouse)
        }
    }

    func scrollbarLocked() -> TermScrollbar {
        let bar = value(GHOSTTY_TERMINAL_DATA_SCROLLBAR, as: GhosttyTerminalScrollbar.self)
            ?? GhosttyTerminalScrollbar(total: 0, offset: 0, len: 0)
        return TermScrollbar(total: Int(clamping: bar.total), offset: Int(clamping: bar.offset), visible: Int(clamping: bar.len))
    }

    /// Puts the viewport's first row at `row`, counted from the top of the
    /// history, as the scrollbar counts.
    public func scroll(toRow row: Int) {
        lock.withLock {
            var behavior = GhosttyTerminalScrollViewport()
            behavior.tag = GHOSTTY_SCROLL_VIEWPORT_ROW
            behavior.value.row = max(0, row)
            ghostty_terminal_scroll_viewport(terminal, behavior)
        }
    }

    /// Back to the newest rows, where output follows.
    public func scrollToBottom() {
        lock.withLock {
            var behavior = GhosttyTerminalScrollViewport()
            behavior.tag = GHOSTTY_SCROLL_VIEWPORT_BOTTOM
            ghostty_terminal_scroll_viewport(terminal, behavior)
        }
    }

    /// Reads one of the terminal's values, under the lock.
    func value<T>(_ data: GhosttyTerminalData, as: T.Type) -> T? {
        let out = UnsafeMutablePointer<T>.allocate(capacity: 1)
        defer { out.deallocate() }
        guard ghostty_terminal_get(terminal, data, out) == GHOSTTY_SUCCESS else { return nil }
        return out.pointee
    }
}

#else

/// Without libghostty-vt in this build (`ios/tools/build-ghostty-vt.sh`
/// makes it), nothing can be made: `init` throws `unavailable`, and the
/// Labs screen says so.
public final class TermEmulator: @unchecked Sendable {
    public static let isAvailable = false
    public var onChange: (@Sendable () -> Void)?

    public init(columns: Int, rows: Int, scrollback: Int = 10_000, scrollbackBytes: Int = 16 << 20) throws {
        throw TermEmulatorError.unavailable
    }

    public func write(_ data: Data) {}
    public func reset() {}
    public func setTheme(_ theme: TermTheme) {}
    @discardableResult
    public func apply(_ event: TermStreamEvent) -> Bool { event != .ended }
    public func consume(_ events: AsyncStream<TermStreamEvent>) async {}
    public var columns: Int { 0 }
    public var rows: Int { 0 }
    public func resize(columns: Int, rows: Int, cellWidth: Int = 0, cellHeight: Int = 0) {}
    public var scrollbar: TermScrollbar { TermScrollbar(total: 0, offset: 0, visible: 0) }
    public var scrollRoute: TermScrollRoute { .local }
    public func scroll(toRow row: Int) {}
    public func scrollToBottom() {}
    public func frame(force: Bool = false) -> TermFrame? { nil }
    public var isHolding: Bool { false }
    public func row(atScreenRow row: Int) -> TermGridRow? { nil }
    public var selection: TermScreenSelection? { nil }
    public func select(_ selection: TermScreenSelection?) {}
    public func word(at point: TermScreenPoint) -> TermScreenSelection? { nil }
    public func everything() -> TermScreenSelection? { nil }
    public func text(_ selection: TermScreenSelection? = nil) -> String? { nil }
}

#endif
