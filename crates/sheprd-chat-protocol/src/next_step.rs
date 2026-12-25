//! The message an agent suggests the person send next, written as a hidden
//! line of its reply (`docs/rich-chat.md`, Suggested next message):
//!
//! ```text
//! Tests pass and the branch is pushed.
//! ::next Commit and open a PR
//! ```
//!
//! A reply may offer up to [`MAX_NEXT_STEPS`] of them, best first, one
//! per line; the first is the main suggestion.
//!
//! A client that shows it as a button says so in the prompt's origin
//! ([`crate::Origin::suggests`]). Every client hides the line, whether or
//! not it offers the button. Each reader of a reply skips code fences
//! itself; this is the rule for one line outside them.
//!
//! A reply that suggests nothing and ends with a question offers [`YES`]
//! instead, so a yes-or-no answer is one tap away ([`Question`]).

use crate::directive::{self, Directive};

/// The most suggestions a reply offers; later ones are dropped.
pub const MAX_NEXT_STEPS: usize = 3;

/// The most characters a suggestion may have; a longer one is dropped, not
/// cut, and its line is still hidden.
pub const MAX_NEXT_CHARS: usize = 200;

/// What `line` of an agent's reply suggests when it is a `::next` line:
/// indented by three spaces at most and no tab, `::next`, and either
/// nothing or at least one space or tab and the suggestion. The text is
/// trimmed, and empty for a bare `::next`, which suggests nothing but is
/// still hidden. `None` when the line is anything else.
pub fn next_line(line: &str) -> Option<&str> {
    let trimmed = line.trim_start_matches(' ');
    if line.len() - trimmed.len() > 3 || trimmed.starts_with('\t') {
        return None;
    }
    let rest = trimmed.trim_end().strip_prefix("::next")?;
    (rest.is_empty() || rest.starts_with([' ', '\t'])).then(|| rest.trim())
}

/// `text`, a [`next_line`]'s, when it can be offered: 1 to
/// [`MAX_NEXT_CHARS`] characters.
pub fn offered(text: &str) -> Option<&str> {
    (1..=MAX_NEXT_CHARS)
        .contains(&text.chars().count())
        .then_some(text)
}

/// The suggestions a reply's `texts` offer, in the order written: each one
/// that can be [`offered`], exact repeats dropped, the first
/// [`MAX_NEXT_STEPS`] kept. `texts` are a reader's `::next` texts outside
/// code, as [`next_line`] gives them.
pub fn collect<'a>(texts: impl IntoIterator<Item = &'a str>) -> Vec<String> {
    let mut steps: Vec<String> = Vec::new();
    for text in texts.into_iter().filter_map(offered) {
        if steps.len() == MAX_NEXT_STEPS {
            break;
        }
        if !steps.iter().any(|step| step == text) {
            steps.push(text.to_owned());
        }
    }
    steps
}

/// What a reply offers when it suggests nothing itself and ends with a
/// question ([`Question`]).
pub const YES: &str = "Yes";

/// Closing marks that may follow a question's mark at a line's end:
/// emphasis, a closing parenthesis, and closing quotes.
const CLOSERS: &[char] = &['*', '_', ')', '"', '\'', '\u{201d}', '\u{2019}', '\u{bb}'];

/// How `text`, one line of prose, bears on whether a reply ends with a
/// question: `Some(true)` when its last mark is `?` (or the full-width
/// `？`), perhaps inside emphasis, parentheses or quotes, `Some(false)` for
/// other prose, and `None` for a blank line or one starting with `::`
/// after three spaces at most, a directive, which leave the answer to the
/// lines before.
pub fn question(text: &str) -> Option<bool> {
    let trimmed = text.trim();
    let unindented = text.trim_start_matches(' ');
    let directive = text.len() - unindented.len() <= 3 && unindented.starts_with("::");
    if trimmed.is_empty() || directive {
        return None;
    }
    Some(
        trimmed
            .trim_end_matches(|c: char| c.is_whitespace() || CLOSERS.contains(&c))
            .ends_with(['?', '\u{ff1f}']),
    )
}

/// Reads a reply line by line to tell whether it ends with a question: its
/// last line of prose asks one ([`question`]), and no code or interaction
/// block follows. A bubble's text counts as prose, without its `:::`. The
/// reader skips code fences itself and gives each of their lines to
/// [`Question::code`]; every other line goes to [`Question::line`], which
/// also tells indented code (four columns after a blank line) from prose.
#[derive(Clone, Copy, Debug)]
pub struct Question {
    asks: bool,
    blank: bool,
    indented: bool,
    form: bool,
}

impl Default for Question {
    fn default() -> Self {
        Self {
            asks: false,
            blank: true,
            indented: false,
            form: false,
        }
    }
}

impl Question {
    /// Reads `line`, outside code fences.
    pub fn line(&mut self, line: &str) {
        if line.trim().is_empty() {
            self.blank = true;
            return;
        }
        if !self.form && (self.blank || self.indented) && columns(line) >= 4 {
            self.code();
            self.indented = true;
            return;
        }
        self.blank = false;
        self.indented = false;
        if self.form {
            self.form = !directive::closes(line);
            return;
        }
        let answer = match directive::line(line) {
            Some(Directive::Interaction { .. }) => {
                self.form = true;
                Some(false)
            }
            Some(Directive::Bubble(opening)) => question(opening.text),
            Some(_) => None,
            None => question(directive::bubble_end(line).unwrap_or(line)),
        };
        if let Some(answer) = answer {
            self.asks = answer;
        }
    }

    /// Reads a line of a fenced code block, or one of its fences.
    pub fn code(&mut self) {
        self.asks = false;
        self.blank = false;
        self.indented = false;
    }

    /// Whether the lines read so far end with a question.
    pub fn asks(&self) -> bool {
        self.asks
    }
}

/// How far `line` is indented, a tab reaching the next multiple of four.
fn columns(line: &str) -> usize {
    let mut width = 0;
    for c in line.chars() {
        match c {
            ' ' => width += 1,
            '\t' => width += 4 - width % 4,
            _ => break,
        }
    }
    width
}
