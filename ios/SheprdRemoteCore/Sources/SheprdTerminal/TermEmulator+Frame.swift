#if canImport(GhosttyVt)
import Foundation
import GhosttyVt

/// Reading the screen out of libghostty-vt's render state, for the renderer.
extension TermEmulator {
    /// What changed since the last call, or nil when nothing did; `force`
    /// returns every row anyway. Each call takes the changes, so one reader
    /// (the view's display link) should call it.
    ///
    /// While the program holds the screen (synchronized output) this keeps
    /// returning the frame it had finished, for at most `holdLimit`.
    public func frame(force: Bool = false) -> TermFrame? {
        lock.withLock {
            if let since = heldSince, Date().timeIntervalSince(since) >= Self.holdLimit {
                var mode = GhosttyTerminalModeConfig(mode: ghostty_mode_new(2026, false), value: false)
                ghostty_terminal_set(terminal, GHOSTTY_TERMINAL_OPT_MODE, &mode)
                heldSince = nil
            }
            if heldSince == nil { ghostty_render_state_update(render, terminal) }
            var dirty = GHOSTTY_RENDER_STATE_DIRTY_FALSE
            ghostty_render_state_get(render, GHOSTTY_RENDER_STATE_DATA_DIRTY, &dirty)
            var colors = GhosttyRenderStateColors()
            colors.size = MemoryLayout<GhosttyRenderStateColors>.stride
            ghostty_render_state_get(render, GHOSTTY_RENDER_STATE_DATA_COLORS, &colors)
            let cursor = cursor(colors)
            guard force || dirty != GHOSTTY_RENDER_STATE_DIRTY_FALSE || cursor != framedCursor else { return nil }
            framedCursor = cursor
            let full = force || dirty == GHOSTTY_RENDER_STATE_DIRTY_FULL

            let palette = Self.palette(colors)
            var columns: UInt16 = 0
            var rows: UInt16 = 0
            ghostty_render_state_get(render, GHOSTTY_RENDER_STATE_DATA_COLS, &columns)
            ghostty_render_state_get(render, GHOSTTY_RENDER_STATE_DATA_ROWS, &rows)

            var changed: [Int: TermGridRow] = [:]
            var iterator: GhosttyRenderStateRowIterator? = rowIterator
            ghostty_render_state_get(render, GHOSTTY_RENDER_STATE_DATA_ROW_ITERATOR, &iterator)
            var y: UInt16 = 0
            var index = 0
            while full ? ghostty_render_state_row_iterator_next(iterator) : ghostty_render_state_row_iterator_next_dirty(iterator, &y) {
                let row = full ? index : Int(y)
                index += 1
                changed[row] = readRow(iterator, palette: palette, columns: Int(columns))
            }

            let frame = TermFrame(
                full: full, columns: Int(columns), rows: Int(rows), changed: changed,
                cursor: cursor, foreground: TermRGB(colors.foreground), background: TermRGB(colors.background),
                scrollbar: scrollbarLocked()
            )
            ghostty_render_state_clean(render)
            return frame
        }
    }

    private func readRow(_ iterator: GhosttyRenderStateRowIterator?, palette: [TermRGB], columns: Int) -> TermGridRow {
        var row = TermGridRow(cells: [])
        row.cells.reserveCapacity(columns)
        var selection = GhosttyRenderStateRowSelection()
        selection.size = MemoryLayout<GhosttyRenderStateRowSelection>.stride
        if ghostty_render_state_row_get(iterator, GHOSTTY_RENDER_STATE_ROW_DATA_SELECTION, &selection) == GHOSTTY_SUCCESS {
            row.selected = Int(selection.start_x)...Int(max(selection.start_x, selection.end_x))
        }
        var cells: GhosttyRenderStateRowCells? = rowCells
        guard ghostty_render_state_row_get(iterator, GHOSTTY_RENDER_STATE_ROW_DATA_CELLS, &cells) == GHOSTTY_SUCCESS else {
            return row
        }
        var scalars = [UInt32](repeating: 0, count: 16)
        while ghostty_render_state_row_cells_next(cells) {
            var cell = TermGridCell()
            var raw: GhosttyCell = 0
            ghostty_render_state_row_cells_get(cells, GHOSTTY_RENDER_STATE_ROW_CELLS_DATA_RAW, &raw)
            cell.width = Self.width(raw)
            var count: UInt32 = 0
            ghostty_render_state_row_cells_get(cells, GHOSTTY_RENDER_STATE_ROW_CELLS_DATA_GRAPHEMES_LEN, &count)
            if count > 0 {
                if Int(count) > scalars.count { scalars = [UInt32](repeating: 0, count: Int(count)) }
                scalars.withUnsafeMutableBufferPointer { buffer in
                    _ = ghostty_render_state_row_cells_get(cells, GHOSTTY_RENDER_STATE_ROW_CELLS_DATA_GRAPHEMES_BUF, buffer.baseAddress)
                }
                cell.scalar = scalars[0]
                if count > 1 { cell.extra = Array(scalars[1..<Int(count)]) }
            }
            var color = GhosttyColorRgb()
            if ghostty_render_state_row_cells_get(cells, GHOSTTY_RENDER_STATE_ROW_CELLS_DATA_BG_COLOR, &color) == GHOSTTY_SUCCESS {
                cell.background = TermRGB(color)
            }
            var styled = false
            ghostty_render_state_row_cells_get(cells, GHOSTTY_RENDER_STATE_ROW_CELLS_DATA_HAS_STYLING, &styled)
            if styled {
                if ghostty_render_state_row_cells_get(cells, GHOSTTY_RENDER_STATE_ROW_CELLS_DATA_FG_COLOR, &color) == GHOSTTY_SUCCESS {
                    cell.foreground = TermRGB(color)
                }
                var style = GhosttyStyle()
                style.size = MemoryLayout<GhosttyStyle>.stride
                ghostty_render_state_row_cells_get(cells, GHOSTTY_RENDER_STATE_ROW_CELLS_DATA_STYLE, &style)
                Self.apply(style, to: &cell, palette: palette)
            }
            row.cells.append(cell)
        }
        return row
    }

    private func cursor(_ colors: GhosttyRenderStateColors) -> TermCursor {
        var state = GhosttyRenderStateCursor()
        state.size = MemoryLayout<GhosttyRenderStateCursor>.stride
        ghostty_render_state_get(render, GHOSTTY_RENDER_STATE_DATA_CURSOR, &state)
        let shape: TermCursor.Shape = switch state.visual_style {
        case GHOSTTY_RENDER_STATE_CURSOR_VISUAL_STYLE_BAR: .bar
        case GHOSTTY_RENDER_STATE_CURSOR_VISUAL_STYLE_UNDERLINE: .underline
        case GHOSTTY_RENDER_STATE_CURSOR_VISUAL_STYLE_BLOCK_HOLLOW: .hollowBlock
        default: .block
        }
        return TermCursor(
            row: state.viewport_has_value ? Int(state.viewport_y) : nil,
            column: state.viewport_has_value ? Int(state.viewport_x) : nil,
            visible: state.visible, blinking: state.blinking, shape: shape,
            wideTail: state.viewport_has_value && state.wide_tail,
            color: colors.cursor_has_value ? TermRGB(colors.cursor) : nil
        )
    }

    // MARK: Rows outside the viewport

    /// A row anywhere in the history, counted as the scrollbar counts: the
    /// one just below the viewport is what smooth scrolling shows partly.
    /// Slower than `frame()`; for a row or two per frame.
    public func row(atScreenRow screenRow: Int) -> TermGridRow? {
        lock.withLock {
            guard screenRow >= 0 else { return nil }
            let columns = Int(value(GHOSTTY_TERMINAL_DATA_COLS, as: UInt16.self) ?? 0)
            var colors = GhosttyRenderStateColors()
            colors.size = MemoryLayout<GhosttyRenderStateColors>.stride
            ghostty_render_state_get(render, GHOSTTY_RENDER_STATE_DATA_COLORS, &colors)
            let palette = Self.palette(colors)
            var row = TermGridRow(cells: [])
            row.cells.reserveCapacity(columns)
            var scalars = [UInt32](repeating: 0, count: 16)
            for column in 0..<columns {
                guard var ref = gridRef(TermScreenPoint(row: screenRow, column: column)) else { return nil }
                var cell = TermGridCell()
                var raw: GhosttyCell = 0
                ghostty_grid_ref_cell(&ref, &raw)
                cell.width = Self.width(raw)
                var count = 0
                let read = scalars.withUnsafeMutableBufferPointer { buffer in
                    ghostty_grid_ref_graphemes(&ref, buffer.baseAddress, buffer.count, &count)
                }
                if read == GHOSTTY_SUCCESS, count > 0 {
                    cell.scalar = scalars[0]
                    if count > 1 { cell.extra = Array(scalars[1..<min(count, scalars.count)]) }
                }
                var content = GHOSTTY_CELL_CONTENT_CODEPOINT
                ghostty_cell_get(raw, GHOSTTY_CELL_DATA_CONTENT_TAG, &content)
                if content == GHOSTTY_CELL_CONTENT_BG_COLOR_PALETTE {
                    var index: UInt8 = 0
                    ghostty_cell_get(raw, GHOSTTY_CELL_DATA_COLOR_PALETTE, &index)
                    cell.background = palette[Int(index)]
                } else if content == GHOSTTY_CELL_CONTENT_BG_COLOR_RGB {
                    var color = GhosttyColorRgb()
                    ghostty_cell_get(raw, GHOSTTY_CELL_DATA_COLOR_RGB, &color)
                    cell.background = TermRGB(color)
                }
                var style = GhosttyStyle()
                style.size = MemoryLayout<GhosttyStyle>.stride
                if ghostty_grid_ref_style(&ref, &style) == GHOSTTY_SUCCESS {
                    cell.foreground = Self.resolve(style.fg_color, palette: palette)
                    if let background = Self.resolve(style.bg_color, palette: palette) { cell.background = background }
                    Self.apply(style, to: &cell, palette: palette)
                }
                row.cells.append(cell)
            }
            if let selected = selectionLocked() {
                row.selected = Self.columns(of: selected, in: screenRow, last: columns - 1)
            }
            return row
        }
    }

    /// The columns of `row` a selection covers.
    static func columns(of selection: TermScreenSelection, in row: Int, last: Int) -> ClosedRange<Int>? {
        guard row >= selection.start.row, row <= selection.end.row, last >= 0 else { return nil }
        let first = row == selection.start.row ? selection.start.column : 0
        let end = row == selection.end.row ? selection.end.column : last
        return first <= end ? first...min(end, last) : nil
    }

    // MARK: Conversions

    func gridRef(_ point: TermScreenPoint) -> GhosttyGridRef? {
        var target = GhosttyPoint()
        target.tag = GHOSTTY_POINT_TAG_SCREEN
        target.value.coordinate = GhosttyPointCoordinate(x: UInt16(clamping: point.column), y: UInt32(clamping: point.row))
        var ref = GhosttyGridRef()
        ref.size = MemoryLayout<GhosttyGridRef>.stride
        guard ghostty_terminal_grid_ref(terminal, target, &ref) == GHOSTTY_SUCCESS else { return nil }
        return ref
    }

    func screenPoint(_ ref: GhosttyGridRef) -> TermScreenPoint? {
        var ref = ref
        var out = GhosttyPointCoordinate()
        guard ghostty_terminal_point_from_grid_ref(terminal, &ref, GHOSTTY_POINT_TAG_SCREEN, &out) == GHOSTTY_SUCCESS else {
            return nil
        }
        return TermScreenPoint(row: Int(out.y), column: Int(out.x))
    }

    static func width(_ raw: GhosttyCell) -> TermCellWidth {
        var wide = GHOSTTY_CELL_WIDE_NARROW
        ghostty_cell_get(raw, GHOSTTY_CELL_DATA_WIDE, &wide)
        return switch wide {
        case GHOSTTY_CELL_WIDE_WIDE: .wide
        case GHOSTTY_CELL_WIDE_SPACER_TAIL: .spacerTail
        case GHOSTTY_CELL_WIDE_SPACER_HEAD: .spacerHead
        default: .narrow
        }
    }

    static func apply(_ style: GhosttyStyle, to cell: inout TermGridCell, palette: [TermRGB]) {
        var flags: TermCellStyle = []
        if style.bold { flags.insert(.bold) }
        if style.italic { flags.insert(.italic) }
        if style.faint { flags.insert(.faint) }
        if style.inverse { flags.insert(.inverse) }
        if style.invisible { flags.insert(.invisible) }
        if style.strikethrough { flags.insert(.strikethrough) }
        if style.overline { flags.insert(.overline) }
        if style.blink { flags.insert(.blink) }
        cell.style = flags
        cell.underline = TermUnderline(rawValue: UInt8(clamping: max(0, style.underline))) ?? .single
        cell.underlineColor = resolve(style.underline_color, palette: palette)
    }

    static func resolve(_ color: GhosttyStyleColor, palette: [TermRGB]) -> TermRGB? {
        switch color.tag {
        case GHOSTTY_STYLE_COLOR_RGB: TermRGB(color.value.rgb)
        case GHOSTTY_STYLE_COLOR_PALETTE: palette[Int(color.value.palette)]
        default: nil
        }
    }

    static func palette(_ colors: GhosttyRenderStateColors) -> [TermRGB] {
        withUnsafeBytes(of: colors.palette) { bytes in
            bytes.bindMemory(to: GhosttyColorRgb.self).map(TermRGB.init)
        }
    }
}

extension TermRGB {
    init(_ color: GhosttyColorRgb) {
        self.init(color.r, color.g, color.b)
    }
}

extension GhosttyColorRgb {
    init(_ color: TermRGB) {
        self.init(r: color.r, g: color.g, b: color.b)
    }
}
#endif
