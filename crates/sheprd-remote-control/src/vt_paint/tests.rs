//! Round trips: the painter's bytes, fed to the same emulator herdr-core
//! panes use, must draw the screen they came from.

use super::{FULL_PAINT, paint};
use crate::{
    ansi::{self, Color, Screen, Style},
    native::tests::fixtures::SCREEN,
};
use sheprd_terminal::{
    BOLD, DIM, Emulator, HIDDEN, ITALIC, REVERSED, STRIKETHROUGH, Size, UNDERLINE,
};
use unicode_width::UnicodeWidthChar;

const COLUMNS: u16 = 48;
const WIDTH: usize = COLUMNS as usize;

type Cells = Vec<Vec<(String, Style)>>;

/// A viewer that starts from a full paint of `first`.
fn viewer(first: &Screen) -> Emulator {
    viewer_at(COLUMNS, first)
}

/// A viewer `columns` wide that starts from a full paint of `first`.
fn viewer_at(columns: u16, first: &Screen) -> Emulator {
    let rows = u16::try_from(first.lines.len()).unwrap();
    let mut emulator = Emulator::new(Size::new(columns, rows).unwrap(), 0);
    emulator.feed(&paint(None, first, usize::from(columns)));
    emulator
}

/// What `screen` should look like, a row of cells per line: no wide-char
/// spacers, no trailing default blanks.
fn expected(screen: &Screen) -> Cells {
    expected_at(COLUMNS, screen)
}

/// What `screen` should look like on a viewer `columns` wide: each row
/// cut before the first cell that crosses the right edge.
fn expected_at(columns: u16, screen: &Screen) -> Cells {
    screen
        .lines
        .iter()
        .map(|line| {
            let mut cells: Vec<(String, Style)> = Vec::new();
            let mut used = 0;
            'runs: for (style, text) in line {
                for c in text.chars() {
                    let width = c.width().unwrap_or(0);
                    match (width, cells.last_mut()) {
                        (0, Some((symbol, _))) => symbol.push(c),
                        (0, None) => {}
                        _ => {
                            used += width;
                            if used > usize::from(columns) {
                                break 'runs;
                            }
                            cells.push((c.to_string(), *style));
                        }
                    }
                }
            }
            trim(cells)
        })
        .collect()
}

/// What the viewer shows, in the same shape as [`expected`].
fn shown(emulator: &Emulator) -> Cells {
    let frame = emulator.frame();
    frame
        .cells
        .chunks(usize::from(frame.width))
        .map(|row| {
            let cells = row
                .iter()
                .filter(|cell| !cell.skip)
                .map(|cell| {
                    let bit = |flag: u16| cell.modifier & flag != 0;
                    let style = Style {
                        fg: color(cell.fg),
                        bg: color(cell.bg),
                        bold: bit(BOLD),
                        dim: bit(DIM),
                        italic: bit(ITALIC),
                        underline: bit(UNDERLINE),
                        reverse: bit(REVERSED),
                        hidden: bit(HIDDEN),
                        strike: bit(STRIKETHROUGH),
                    };
                    (cell.symbol.clone(), style)
                })
                .collect();
            trim(cells)
        })
        .collect()
}

fn trim(mut cells: Vec<(String, Style)>) -> Vec<(String, Style)> {
    while cells
        .last()
        .is_some_and(|(symbol, style)| symbol == " " && *style == Style::default())
    {
        cells.pop();
    }
    cells
}

/// The emulator's color encoding, in the screen's terms.
fn color(value: u32) -> Color {
    match (value >> 24, value & 0xff_ffff) {
        (0, 0) => Color::Default,
        (0, named) => Color::Named(u8::try_from(named - 1).unwrap()),
        (1, index) => {
            // The parser's own palette, so both sides agree.
            ansi::parse(&format!("\x1b[38;5;{index}mx")).lines[0][0]
                .0
                .fg
        }
        (_, rgb) => {
            let [_, r, g, b] = rgb.to_be_bytes();
            Color::Rgb(r, g, b)
        }
    }
}

fn assert_shows(emulator: &Emulator, screen: &Screen) {
    assert_eq!(shown(emulator), expected(screen));
}

/// Paints each screen after the first as a diff and checks every step.
fn round_trip(texts: &[&str]) {
    round_trip_at(COLUMNS, texts);
}

/// [`round_trip`] on a viewer `columns` wide; every step must be a diff.
fn round_trip_at(columns: u16, texts: &[&str]) {
    let screens: Vec<Screen> = texts.iter().map(|text| ansi::parse(text)).collect();
    let mut emulator = viewer_at(columns, &screens[0]);
    assert_eq!(shown(&emulator), expected_at(columns, &screens[0]));
    for (step, pair) in screens.windows(2).enumerate() {
        let bytes = paint(Some(&pair[0]), &pair[1], usize::from(columns));
        if pair[0].columns == pair[1].columns && pair[0].lines.len() == pair[1].lines.len() {
            assert!(!bytes.starts_with(FULL_PAINT), "step {step}");
        }
        emulator.feed(&bytes);
        assert_eq!(
            shown(&emulator),
            expected_at(columns, &pair[1]),
            "step {step}"
        );
    }
}

#[test]
fn the_term_screen_fixture_round_trips() {
    let screen = ansi::parse(SCREEN);
    let bytes = paint(None, &screen, WIDTH);
    assert!(bytes.starts_with(FULL_PAINT));
    assert_shows(&viewer(&screen), &screen);
}

#[test]
fn every_attribute_and_color_round_trips() {
    round_trip(&[
        "\x1b[1mb\x1b[2md\x1b[22;3mi\x1b[4mu\x1b[7mr\x1b[8mh\x1b[0;9ms\x1b[m.\n\
         \x1b[30ma\x1b[31mb\x1b[37mc\x1b[90md\x1b[97me\x1b[40mf\x1b[47mg\x1b[100mh\x1b[107mi\n\
         \x1b[38;5;3mn\x1b[38;5;196mc\x1b[48;5;240mg\x1b[38;2;1;2;3mr\x1b[48;2;250;128;0mb\n\
         \x1b[1;2;31;44mboth\x1b[22mnone\x1b[1mbold",
        "\x1b[2mb\x1b[1md\x1b[23mi\x1b[24mu\x1b[27mr\x1b[28mh\x1b[29ms.\n\
         \x1b[39ma\x1b[49mb\x1b[36mc\x1b[91md\x1b[96me\x1b[41mf\x1b[46mg\x1b[101mh\x1b[106mi\n\
         \x1b[38;5;231mn\x1b[38;5;16mc\x1b[48;5;255mg\x1b[38;2;95;135;175mr\x1b[48;2;8;8;8mb\n\
         \x1b[1;2;31;44mboth\x1b[22mnone\x1b[1mbold",
    ]);
}

#[test]
fn changed_rows_round_trip() {
    round_trip(&[
        "$ cargo test\nrunning 3 tests\n\x1b[32mok\x1b[0m one\n\n\x1b[44m status bar \x1b[0m",
        // A middle span, a longer row, and a style change only.
        "$ cargo build\nrunning 3 tests and more\n\x1b[31mok\x1b[0m one\n\n\x1b[44m status bar \x1b[0m",
        // Shorter rows erase their old tail, a blank row gains text.
        "$ c\nrunning\n\nnew\n\x1b[44m status \x1b[0m",
        // A colored tail that stays put while its head changes.
        "$ cx\nrunnin\n\nnew\n\x1b[45m status \x1b[0m",
        // Everything blank.
        "\n\n\n\n",
    ]);
}

#[test]
fn wide_cells_and_marks_round_trip() {
    round_trip(&[
        "中文 text\n🎉 party 🎉\ne\u{301}te\u{301}\nab",
        // Wide to narrow at the same columns, and narrow to wide.
        "ab文 text\n🎉 party xx\nete\u{301}\n中",
        "中文字 text\nx🎉party 🎉\ne\u{301}te\n中b",
    ]);
}

#[test]
fn unchanged_screens_paint_nothing() {
    let screen = ansi::parse(SCREEN);
    assert!(paint(Some(&screen), &ansi::parse(SCREEN), WIDTH).is_empty());
}

#[test]
fn a_row_count_or_width_change_repaints_in_full() {
    let first = ansi::parse("one\ntwo\nthree");
    let mut emulator = viewer(&first);
    let wider = ansi::parse("one\ntwo\nthree and four");
    let bytes = paint(Some(&first), &wider, WIDTH);
    assert!(bytes.starts_with(FULL_PAINT));
    emulator.feed(&bytes);
    assert_shows(&emulator, &wider);
    let taller = ansi::parse("one\ntwo\nthree and four\nfive");
    assert!(paint(Some(&wider), &taller, WIDTH).starts_with(FULL_PAINT));
}

#[test]
fn the_cursor_ends_after_the_last_text() {
    let screen = ansi::parse("one\n\x1b[32m❯\x1b[0m ls\n\n");
    let cursor = viewer(&screen).frame().cursor.unwrap();
    assert_eq!((cursor.x, cursor.y), (4, 1));
    let blank = ansi::parse("\n\n");
    let cursor = viewer(&blank).frame().cursor.unwrap();
    assert_eq!((cursor.x, cursor.y), (0, 0));
}

#[test]
fn attributes_switch_by_the_shorter_route() {
    let first = ansi::parse("\x1b[1;3;4;31mx");
    let next = ansi::parse("\x1b[1;3;4;31mx\x1b[0;34my");
    let bytes = paint(Some(&first), &next, WIDTH);
    let text = String::from_utf8(bytes).unwrap();
    assert!(text.contains("\x1b[0;34my"), "{text:?}");
    let next = ansi::parse("\x1b[1;3;4;31mx\x1b[1;3;4;32my");
    let text = String::from_utf8(paint(Some(&first), &next, WIDTH)).unwrap();
    assert!(text.contains("\x1b[32my"), "{text:?}");
}

/// An agent's screen: a transcript, a spinner, and a status line.
fn agent_screen(frame: usize, tokens: usize) -> String {
    let mut text = String::new();
    for line in 0..30 {
        text.push_str(&format!(
            "\x1b[2m{line:>3}\x1b[0m \x1b[36m● Read\x1b[0m(src/module_{line}.rs) \x1b[90m{} lines\x1b[0m\n",
            line * 17
        ));
    }
    let spinner = ["⠋", "⠙", "⠹", "⠸"][frame % 4];
    text.push_str(&format!(
        "\x1b[33m{spinner}\x1b[0m Thinking… \x1b[2m({tokens} tokens · esc to interrupt)\x1b[0m\n"
    ));
    text.push_str("\x1b[7m opus · ~/code/sheprd · main \x1b[0m");
    text
}

#[test]
fn diffs_of_agent_output_are_far_smaller_than_full_paints() {
    let mut previous = ansi::parse(&agent_screen(0, 1200));
    let mut emulator = viewer(&previous);
    for frame in 1..8 {
        let next = ansi::parse(&agent_screen(frame, 1200 + frame * 37));
        let diff = paint(Some(&previous), &next, WIDTH);
        let full = paint(None, &next, WIDTH);
        assert!(
            diff.len() * 20 < full.len(),
            "{} vs {}",
            diff.len(),
            full.len()
        );
        emulator.feed(&diff);
        assert_shows(&emulator, &next);
        previous = next;
    }
}

/// A small deterministic generator, so failures reproduce.
struct Lcg(u64);

impl Lcg {
    fn next(&mut self, below: usize) -> usize {
        self.0 = self
            .0
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        usize::try_from(self.0 >> 33).unwrap() % below
    }
}

fn random_screen(rng: &mut Lcg, rows: usize) -> String {
    const SGR: [&str; 12] = [
        "0",
        "1",
        "2",
        "3;4",
        "7",
        "9",
        "31",
        "44",
        "92",
        "38;5;208",
        "48;2;10;20;30",
        "22;24",
    ];
    const TEXT: [&str; 8] = ["a", "bc", " ", "  ", "中", "🎉", "e\u{301}", "xyz"];
    (0..rows)
        .map(|_| {
            let mut line = String::new();
            let mut width = 0;
            for _ in 0..rng.next(10) {
                if rng.next(3) == 0 {
                    line.push_str(&format!("\x1b[{}m", SGR[rng.next(SGR.len())]));
                }
                let text = TEXT[rng.next(TEXT.len())];
                let cells: usize = text.chars().map(|c| c.width().unwrap_or(0)).sum();
                if width + cells <= usize::from(COLUMNS) {
                    line.push_str(text);
                    width += cells;
                }
            }
            line
        })
        .collect::<Vec<_>>()
        .join("\n")
}

#[test]
fn random_screen_sequences_round_trip() {
    let mut rng = Lcg(7);
    let rows = 8;
    // A full-width first row keeps the width, so every step is a diff.
    let ruler = "-".repeat(usize::from(COLUMNS));
    let mut lines: Vec<String> = std::iter::once(ruler)
        .chain(
            random_screen(&mut rng, rows - 1)
                .split('\n')
                .map(str::to_owned),
        )
        .collect();
    let mut previous = ansi::parse(&lines.join("\n"));
    let mut emulator = viewer(&previous);
    for step in 0..500 {
        // Change a few rows; the rest stay, as on a live screen.
        for _ in 0..=rng.next(3) {
            let row = 1 + rng.next(rows - 1);
            lines[row] = random_screen(&mut rng, 1);
        }
        let next = ansi::parse(&lines.join("\n"));
        let bytes = paint(Some(&previous), &next, WIDTH);
        assert!(!bytes.starts_with(FULL_PAINT), "step {step}");
        emulator.feed(&bytes);
        assert_eq!(shown(&emulator), expected(&next), "step {step}");
        previous = next;
    }
}

#[test]
fn rows_wider_than_the_viewer_round_trip() {
    round_trip_at(
        4,
        &[
            "abcde\n------",
            // Shorter, but still at least as wide as the viewer.
            "abcd\n------",
            // A change past the edge only, then one at the edge.
            "abcdXf\n------",
            "abcdYf\n------",
            "abcZYf\n------",
            // A wide cell straddling the edge is cut with what follows.
            "abc中\n------",
            "ab中d\n------",
            "a\n------",
        ],
    );
}

#[test]
fn random_screens_wider_than_the_viewer_round_trip() {
    const NARROW: u16 = 7;
    let mut rng = Lcg(11);
    let rows = 6;
    // A full-width first row keeps the screen's width, so every step is a
    // diff; every row may run past the narrow viewer's edge.
    let ruler = "-".repeat(usize::from(COLUMNS));
    let mut lines: Vec<String> = std::iter::once(ruler)
        .chain(
            random_screen(&mut rng, rows - 1)
                .split('\n')
                .map(str::to_owned),
        )
        .collect();
    let mut texts = vec![lines.join("\n")];
    for _ in 0..300 {
        for _ in 0..=rng.next(3) {
            let row = 1 + rng.next(rows - 1);
            lines[row] = random_screen(&mut rng, 1);
        }
        texts.push(lines.join("\n"));
    }
    let texts: Vec<&str> = texts.iter().map(String::as_str).collect();
    round_trip_at(NARROW, &texts);
}
