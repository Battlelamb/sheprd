//! A Herdr 1 pane's screen as VT bytes, so a phone running a real terminal
//! emulator can show panes that only give cell screens (`pane.read`).
//!
//! [`paint`] turns a screen, or the change from the previous one, into the
//! escape codes that draw it: a full paint resets attributes, turns autowrap
//! off (an over-wide row then stays on its row instead of pushing the rest
//! down), clears, and draws every row; a diff moves to each changed span of
//! each changed row, switches attributes as little as it can, writes the
//! text, and erases what is left of a row that got shorter. The output only
//! ever holds SGR, cursor moves, erases, and the screen's own printable text,
//! which [`ansi::parse`] already stripped of every control character.
//!
//! Rows are clipped to the viewer's width (the `columns` of its
//! `term_attach`), so nothing is ever drawn or erased past its right edge:
//! with autowrap off a terminal clamps such moves to the last column, and
//! a diff that relied on them would overwrite or erase what shows there.
//!
//! The screen carries no cursor, so a paint leaves it after the last
//! non-blank row's text, where a shell prompt waits.

use crate::ansi::{self, Color, Style};
use std::{borrow::Cow, fmt::Write as _, io::Write as _};
use unicode_width::UnicodeWidthChar;

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests;

/// What a full paint starts with: default attributes, autowrap off, the
/// cursor home, and the screen cleared.
const FULL_PAINT: &[u8] = b"\x1b[0m\x1b[?7l\x1b[H\x1b[2J";

/// The bytes that turn `prev` (what a viewer `columns` wide shows) into
/// `next`, or a full paint of `next` without one. A row count or width
/// change repaints in full. Identical screens give no bytes.
pub(crate) fn paint(prev: Option<&ansi::Screen>, next: &ansi::Screen, columns: usize) -> Vec<u8> {
    let rows: Vec<Row> = next
        .lines
        .iter()
        .map(|line| Row::new(line, columns))
        .collect();
    let mut painter = Painter::default();
    match prev {
        Some(prev) if prev.lines.len() == next.lines.len() && prev.columns == next.columns => {
            for (index, (old, new)) in prev.lines.iter().zip(&rows).enumerate() {
                painter.update(index, &Row::new(old, columns), new);
            }
            if painter.out.is_empty() {
                return painter.out;
            }
        }
        _ => {
            painter.out.extend_from_slice(FULL_PAINT);
            painter.at = Some((0, 0));
            for (index, row) in rows.iter().enumerate() {
                if !row.cells.is_empty() {
                    painter.write(index, 0, &row.cells);
                }
            }
        }
    }
    painter.pen(Style::default());
    let rest = rows
        .iter()
        .rposition(|row| !row.cells.is_empty())
        .map_or((0, 0), |index| (index, rows[index].width()));
    painter.goto(rest.0, rest.1);
    painter.out
}

/// One screen cell: a character (with any zero-width marks after it) and
/// how many columns it takes.
#[derive(Clone, Eq, PartialEq)]
struct Cell<'a> {
    style: Style,
    text: Cow<'a, str>,
    width: usize,
}

/// A row's cells that fit the viewer, without the trailing default blanks
/// an erase leaves.
struct Row<'a> {
    cells: Vec<Cell<'a>>,
}

impl<'a> Row<'a> {
    /// The cells of `runs` up to `columns`: the first cell that would cross
    /// the viewer's edge (a wide one in its last column, too) ends the row.
    fn new(runs: &'a [(Style, String)], columns: usize) -> Self {
        let mut cells: Vec<Cell<'a>> = Vec::new();
        let mut used = 0;
        'runs: for (style, text) in runs {
            for (start, c) in text.char_indices() {
                let width = c.width().unwrap_or(0);
                if width == 0 {
                    // A combining mark joins the cell before it, as a
                    // terminal joins it; one at a row's start is dropped.
                    if let Some(cell) = cells.last_mut() {
                        cell.text.to_mut().push(c);
                    }
                    continue;
                }
                used += width;
                if used > columns {
                    break 'runs;
                }
                cells.push(Cell {
                    style: *style,
                    text: Cow::Borrowed(&text[start..start + c.len_utf8()]),
                    width,
                });
            }
        }
        while cells
            .last()
            .is_some_and(|cell| cell.text == " " && cell.style == Style::default())
        {
            cells.pop();
        }
        Self { cells }
    }

    fn width(&self) -> usize {
        width(&self.cells)
    }
}

fn width(cells: &[Cell]) -> usize {
    cells.iter().map(|cell| cell.width).sum()
}

#[derive(Default)]
struct Painter {
    out: Vec<u8>,
    /// The viewer's attributes so far; every paint starts and ends at the
    /// default.
    pen: Style,
    /// Where the viewer's cursor is, when known.
    at: Option<(usize, usize)>,
}

impl Painter {
    /// Redraws the part of row `index` that differs between `old` and `new`.
    fn update(&mut self, index: usize, old: &Row, new: &Row) {
        let (old, new) = (&old.cells, &new.cells);
        if old == new {
            return;
        }
        let prefix = old.iter().zip(new).take_while(|(a, b)| a == b).count();
        let most = old.len().min(new.len()) - prefix;
        let suffix = old
            .iter()
            .rev()
            .zip(new.iter().rev())
            .take(most)
            .take_while(|(a, b)| a == b)
            .count();
        let column = width(&new[..prefix]);
        // A shared tail is skipped only when it sits at the same columns.
        let aligned =
            suffix > 0 && width(&old[..old.len() - suffix]) == width(&new[..new.len() - suffix]);
        let end = if aligned {
            new.len() - suffix
        } else {
            new.len()
        };
        if end > prefix {
            self.write(index, column, &new[prefix..end]);
        }
        if !aligned && width(old) > width(new) {
            self.goto(index, width(new));
            // An erase fills with the current background.
            self.pen(Style::default());
            self.out.extend_from_slice(b"\x1b[K");
        }
    }

    fn write(&mut self, row: usize, column: usize, cells: &[Cell]) {
        self.goto(row, column);
        for cell in cells {
            self.pen(cell.style);
            self.out.extend_from_slice(cell.text.as_bytes());
        }
        self.at = Some((row, column + width(cells)));
    }

    /// Moves the cursor to `row`, `column` (zero-based) unless it is there.
    fn goto(&mut self, row: usize, column: usize) {
        match self.at {
            Some(at) if at == (row, column) => return,
            Some((above, _)) if column == 0 && above + 1 == row => {
                self.out.extend_from_slice(b"\r\n");
            }
            Some((same, _)) if column == 0 && same == row => self.out.push(b'\r'),
            _ if column == 0 => {
                let _ = write!(self.out, "\x1b[{}H", row + 1);
            }
            _ => {
                let _ = write!(self.out, "\x1b[{};{}H", row + 1, column + 1);
            }
        }
        self.at = Some((row, column));
    }

    /// Switches the viewer to `style`, by changing only what differs or by
    /// resetting first, whichever is shorter.
    fn pen(&mut self, style: Style) {
        if self.pen == style {
            return;
        }
        let changes = sgr(self.pen, style);
        let from_reset = match sgr(Style::default(), style) {
            codes if codes.is_empty() => "0".to_owned(),
            codes => format!("0;{codes}"),
        };
        let codes = if changes.len() <= from_reset.len() {
            changes
        } else {
            from_reset
        };
        let _ = write!(self.out, "\x1b[{codes}m");
        self.pen = style;
    }
}

/// The SGR parameters that turn `from` into `to`, `;`-separated.
fn sgr(from: Style, to: Style) -> String {
    let mut codes = Vec::new();
    // 22 clears bold and dim together.
    if (from.bold && !to.bold) || (from.dim && !to.dim) {
        codes.push("22".to_owned());
        if to.bold {
            codes.push("1".to_owned());
        }
        if to.dim {
            codes.push("2".to_owned());
        }
    } else {
        if to.bold && !from.bold {
            codes.push("1".to_owned());
        }
        if to.dim && !from.dim {
            codes.push("2".to_owned());
        }
    }
    for (was, is, on, off) in [
        (from.italic, to.italic, "3", "23"),
        (from.underline, to.underline, "4", "24"),
        (from.reverse, to.reverse, "7", "27"),
        (from.hidden, to.hidden, "8", "28"),
        (from.strike, to.strike, "9", "29"),
    ] {
        if was != is {
            codes.push(if is { on } else { off }.to_owned());
        }
    }
    if from.fg != to.fg {
        codes.push(color(to.fg, Layer::Foreground));
    }
    if from.bg != to.bg {
        codes.push(color(to.bg, Layer::Background));
    }
    codes.join(";")
}

#[derive(Clone, Copy)]
enum Layer {
    Foreground,
    Background,
}

fn color(color: Color, layer: Layer) -> String {
    let (base, bright, extended) = match layer {
        Layer::Foreground => (30, 90, 38),
        Layer::Background => (40, 100, 48),
    };
    let mut code = String::new();
    let _ = match color {
        Color::Default => write!(code, "{}", base + 9),
        Color::Named(index @ 0..=7) => write!(code, "{}", base + u16::from(index)),
        Color::Named(index @ 8..=15) => write!(code, "{}", bright + u16::from(index) - 8),
        Color::Named(index) => write!(code, "{extended};5;{index}"),
        Color::Rgb(r, g, b) => match palette_index(r, g, b) {
            Some(index) => write!(code, "{extended};5;{index}"),
            None => write!(code, "{extended};2;{r};{g};{b}"),
        },
    };
    code
}

/// The 256-color palette entry (16 and up) that is exactly this color, as
/// [`ansi::parse`] turned it into RGB: shorter on the wire, and the viewer's
/// palette applies.
fn palette_index(r: u8, g: u8, b: u8) -> Option<u8> {
    let level = |value: u8| match value {
        0 => Some(0),
        95 | 135 | 175 | 215 | 255 => Some((value - 55) / 40),
        _ => None,
    };
    if let (Some(r), Some(g), Some(b)) = (level(r), level(g), level(b)) {
        return Some(16 + 36 * r + 6 * g + b);
    }
    (r == g && g == b && (8..=238).contains(&r) && (r - 8).is_multiple_of(10))
        .then(|| 232 + (r - 8) / 10)
}
