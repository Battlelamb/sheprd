//! Shadow terminal screen tracker for raw PTY passthrough (`attach_pty`).
//!
//! Keeps a lightweight, zero-scrollback `sheprd_terminal::Emulator` in lockstep
//! with the attached PTY stream so returning from local copy mode (`Prefix + [`)
//! can faithfully rebuild fullscreen alternate-screen views (`vim`, `less`,
//! `htop`) — cells, colors, attributes, cursor, and active input modes — even
//! when the remote program is completely idle and ignores `SIGWINCH`.

use std::fmt::Write as _;

use sheprd_terminal::{
    BOLD, DIM, Emulator, HIDDEN, ITALIC, Modes, MouseEncoding, MouseReporting, REVERSED,
    STRIKETHROUGH, Size, UNDERLINE,
};

/// Escape sequence written on every attach exit path (after stopping the
/// holder output reader) to leave alternate screen, disable mouse/focus/paste/
/// keypad/cursor modes, reset SGR attributes, and restore the visible cursor.
pub(crate) const TERMINAL_MODE_RESET: &[u8] = concat!(
    "\x1b[?1000l\x1b[?1002l\x1b[?1003l\x1b[?1005l\x1b[?1006l\x1b[?1015l",
    "\x1b[?1004l\x1b[?1007l\x1b[?2004l\x1b[?1l\x1b>\x1b[20l",
    "\x1b[?1049l\x1b[0m\x1b[0 q\x1b[?25h",
)
.as_bytes();

/// Color encoding tags from `sheprd_terminal::cells`.
const COLOR_INDEXED_TAG: u32 = 1 << 24;
const COLOR_RGB_TAG: u32 = 2 << 24;
const COLOR_TAG_MASK: u32 = 0xff << 24;

/// Shadow viewport emulator with zero scrollback history and no stored pixels.
pub(crate) struct ShadowScreen {
    emulator: Option<Emulator>,
}

impl ShadowScreen {
    pub(crate) fn new(cols: u16, rows: u16) -> Self {
        let size = clamped_size(cols, rows);
        let emulator = size.map(|s| Emulator::new(s, 0).without_images());
        Self { emulator }
    }

    pub(crate) fn feed(&mut self, bytes: &[u8]) {
        if let Some(emulator) = &mut self.emulator {
            emulator.feed(bytes);
        }
    }

    pub(crate) fn resize(&mut self, cols: u16, rows: u16) {
        if let (Some(emulator), Some(size)) = (&mut self.emulator, clamped_size(cols, rows)) {
            emulator.resize(size);
        }
    }

    pub(crate) fn is_alt_screen(&self) -> bool {
        self.emulator
            .as_ref()
            .is_some_and(|emulator| emulator.modes().alt_screen)
    }

    /// Rebuilds the entire visible viewport (alt-screen entry if active, all
    /// cells with colors and SGR attributes, cursor position/shape/visibility,
    /// and every active terminal input mode) as an ANSI byte stream.
    pub(crate) fn render_restore_sequence(&self) -> Vec<u8> {
        let Some(emulator) = &self.emulator else {
            return Vec::new();
        };
        let modes = emulator.modes();
        let frame = emulator.frame();
        let width = usize::from(frame.width);
        let height = usize::from(frame.height);

        let mut out = String::with_capacity(width.saturating_mul(height).saturating_mul(2) + 256);
        // Start from a clean, known outer-terminal state before rebuilding.
        if let Ok(reset) = std::str::from_utf8(TERMINAL_MODE_RESET) {
            out.push_str(reset);
        }
        if modes.alt_screen {
            out.push_str("\x1b[?1049h");
        }
        // Hide cursor while repainting to prevent flicker, then clear + home.
        out.push_str("\x1b[?25l\x1b[2J\x1b[H");

        let mut cur_fg = 0u32;
        let mut cur_bg = 0u32;
        let mut cur_mod = 0u16;

        for row in 0..height {
            if row > 0 {
                let _ = write!(out, "\x1b[{};1H", row + 1);
            }
            let row_start = row.saturating_mul(width);
            let row_end = row_start.saturating_add(width).min(frame.cells.len());
            for cell in &frame.cells[row_start..row_end] {
                if cell.skip {
                    continue;
                }
                if cell.fg != cur_fg || cell.bg != cur_bg || cell.modifier != cur_mod {
                    write_sgr(&mut out, cell.fg, cell.bg, cell.modifier);
                    cur_fg = cell.fg;
                    cur_bg = cell.bg;
                    cur_mod = cell.modifier;
                }
                if cell.symbol.is_empty() {
                    out.push(' ');
                } else {
                    for ch in cell.symbol.chars() {
                        if !ch.is_control() {
                            out.push(ch);
                        }
                    }
                }
            }
        }

        // Reset SGR attributes before positioning cursor and restoring modes.
        out.push_str("\x1b[0m");

        if let Some(cursor) = frame.cursor {
            let _ = write!(
                out,
                "\x1b[{};{}H",
                usize::from(cursor.y) + 1,
                usize::from(cursor.x) + 1
            );
            let _ = write!(out, "\x1b[{} q", cursor.shape);
            if cursor.visible {
                out.push_str("\x1b[?25h");
            } else {
                out.push_str("\x1b[?25l");
            }
        } else {
            out.push_str("\x1b[?25h");
        }

        write_modes_restore(&modes, &mut out);
        out.into_bytes()
    }

    /// Re-enables active non-screen input modes (bracketed paste, mouse,
    /// focus, application cursor/keypad) on the primary screen after leaving
    /// a temporary alternate-screen overlay such as local copy mode.
    pub(crate) fn render_modes_only(&self) -> Vec<u8> {
        let Some(emulator) = &self.emulator else {
            return Vec::new();
        };
        let mut out = String::with_capacity(64);
        write_modes_restore(&emulator.modes(), &mut out);
        out.into_bytes()
    }
}

fn clamped_size(cols: u16, rows: u16) -> Option<Size> {
    let cols = cols.clamp(1, 500);
    let rows = rows.clamp(1, 200);
    Size::new(cols, rows).or_else(|_| Size::new(80, 24)).ok()
}

fn write_sgr(out: &mut String, fg: u32, bg: u32, modifier: u16) {
    out.push_str("\x1b[0");
    if modifier & BOLD != 0 {
        out.push_str(";1");
    }
    if modifier & DIM != 0 {
        out.push_str(";2");
    }
    if modifier & ITALIC != 0 {
        out.push_str(";3");
    }
    if modifier & UNDERLINE != 0 {
        out.push_str(";4");
    }
    if modifier & REVERSED != 0 {
        out.push_str(";7");
    }
    if modifier & HIDDEN != 0 {
        out.push_str(";8");
    }
    if modifier & STRIKETHROUGH != 0 {
        out.push_str(";9");
    }
    write_sgr_color(out, fg, true);
    write_sgr_color(out, bg, false);
    out.push('m');
}

fn write_sgr_color(out: &mut String, encoded: u32, is_fg: bool) {
    let tag = encoded & COLOR_TAG_MASK;
    let payload = encoded & 0x00ff_ffff;
    match tag {
        0 => match payload {
            0 => {}
            1..=8 => {
                let base = if is_fg { 30 } else { 40 };
                let _ = write!(out, ";{}", base + (payload - 1));
            }
            9..=16 => {
                let base = if is_fg { 90 } else { 100 };
                let _ = write!(out, ";{}", base + (payload - 9));
            }
            _ => {}
        },
        COLOR_INDEXED_TAG => {
            let prefix = if is_fg { 38 } else { 48 };
            let _ = write!(out, ";{prefix};5;{}", payload & 0xff);
        }
        COLOR_RGB_TAG => {
            let prefix = if is_fg { 38 } else { 48 };
            let r = (payload >> 16) & 0xff;
            let g = (payload >> 8) & 0xff;
            let b = payload & 0xff;
            let _ = write!(out, ";{prefix};2;{r};{g};{b}");
        }
        _ => {}
    }
}

fn write_modes_restore(modes: &Modes, out: &mut String) {
    if modes.app_cursor {
        out.push_str("\x1b[?1h");
    }
    if modes.app_keypad {
        out.push_str("\x1b=");
    }
    if modes.bracketed_paste {
        out.push_str("\x1b[?2004h");
    }
    if modes.focus_reporting {
        out.push_str("\x1b[?1004h");
    }
    if modes.alternate_scroll {
        out.push_str("\x1b[?1007h");
    }
    if modes.line_feed_new_line {
        out.push_str("\x1b[20h");
    }
    match modes.mouse {
        MouseReporting::Off => {}
        MouseReporting::Click => out.push_str("\x1b[?1000h"),
        MouseReporting::Drag => out.push_str("\x1b[?1002h"),
        MouseReporting::Motion => out.push_str("\x1b[?1003h"),
    }
    match modes.mouse_encoding {
        MouseEncoding::X10 => {}
        MouseEncoding::Utf8 => out.push_str("\x1b[?1005h"),
        MouseEncoding::Sgr => out.push_str("\x1b[?1006h"),
    }
    if modes.kitty_keyboard > 0 {
        // Use `CSI = flags ; 1 u` (replace current flags) rather than
        // `CSI > flags u` (push) so returning from copy mode never adds an
        // unmatched stack entry that would outlive the program's own `CSI < u`.
        let _ = write!(out, "\x1b[={};1u", modes.kitty_keyboard);
    }
}
