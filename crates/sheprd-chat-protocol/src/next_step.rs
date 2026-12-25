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
//! instead, so a yes-or-no answer is one tap away ([`question`]).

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

/// What a reply offers when it suggests nothing itself and its last prose
/// line asks a question ([`question`]).
pub const YES: &str = "Yes";

/// Closing marks that may follow a question's mark at a line's end:
/// emphasis, a closing parenthesis, and closing quotes.
const CLOSERS: &[char] = &['*', '_', ')', '"', '\'', '\u{201d}', '\u{2019}', '\u{bb}'];

/// How `line` of a reply, outside code, bears on whether the reply ends
/// with a question: `Some(true)` for prose whose last mark is `?` (or the
/// full-width `？`), perhaps inside emphasis, parentheses or quotes,
/// `Some(false)` for other prose, and `None` for a blank line or a
/// directive (`::` or `:::` after three spaces at most), which leave the
/// answer to the lines before. The reply asks when its last line with an
/// answer gives `true`; a reader counts a code block as `false`.
pub fn question(line: &str) -> Option<bool> {
    let text = line.trim();
    let unindented = line.trim_start_matches(' ');
    let directive = line.len() - unindented.len() <= 3 && unindented.starts_with("::");
    if text.is_empty() || directive {
        return None;
    }
    Some(
        text.trim_end_matches(|c: char| c.is_whitespace() || CLOSERS.contains(&c))
            .ends_with(['?', '\u{ff1f}']),
    )
}
