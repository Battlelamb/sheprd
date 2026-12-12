//! Markdown formatting for the long-form editor's toolbar: each mark
//! rewrites the text around the selection and says what to select after,
//! and a second press on the same selection takes the mark off again.

use std::ops::Range;

/// What a toolbar button writes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Mark {
    Heading,
    Bold,
    Italic,
    Code,
    Bullet,
    Numbered,
    Link,
    CodeBlock,
}

impl Mark {
    /// Every mark, in the toolbar's order.
    pub(crate) const ALL: [Self; 8] = [
        Self::Heading,
        Self::Bold,
        Self::Italic,
        Self::Code,
        Self::Bullet,
        Self::Numbered,
        Self::Link,
        Self::CodeBlock,
    ];
}

/// `text` with `mark` applied to `selected`, and the range to select after.
pub(crate) fn apply(mark: Mark, text: &str, selected: Range<usize>) -> (String, Range<usize>) {
    let selected = clamp(text, selected);
    match mark {
        Mark::Bold => inline(text, selected, "**"),
        Mark::Italic => inline(text, selected, "_"),
        Mark::Code => inline(text, selected, "`"),
        Mark::Link => link(text, selected),
        Mark::Heading => lines(text, selected, |_| "## ".into(), |line| strip(line, "## ")),
        Mark::Bullet => lines(text, selected, |_| "- ".into(), |line| strip(line, "- ")),
        Mark::Numbered => lines(text, selected, |n| format!("{n}. "), numbered),
        Mark::CodeBlock => fence(text, selected),
    }
}

fn clamp(text: &str, range: Range<usize>) -> Range<usize> {
    let snap = |mut offset: usize| {
        offset = offset.min(text.len());
        while !text.is_char_boundary(offset) {
            offset -= 1;
        }
        offset
    };
    let (start, end) = (snap(range.start), snap(range.end));
    start.min(end)..start.max(end)
}

/// Wraps the selection in `mark`, or unwraps it when the mark already
/// surrounds it, inside or just outside.
fn inline(text: &str, selected: Range<usize>, mark: &str) -> (String, Range<usize>) {
    let m = mark.len();
    let (before, inner, after) = (
        &text[..selected.start],
        &text[selected.clone()],
        &text[selected.end..],
    );
    if before.ends_with(mark) && after.starts_with(mark) {
        let out = format!("{}{inner}{}", &before[..before.len() - m], &after[m..]);
        return (out, selected.start - m..selected.end - m);
    }
    if inner.len() >= 2 * m && inner.starts_with(mark) && inner.ends_with(mark) {
        let bare = &inner[m..inner.len() - m];
        let out = format!("{before}{bare}{after}");
        return (out, selected.start..selected.start + bare.len());
    }
    let out = format!("{before}{mark}{inner}{mark}{after}");
    (out, selected.start + m..selected.end + m)
}

/// `[selection](…)` with the caret where the address goes, or inside the
/// brackets when nothing is selected.
fn link(text: &str, selected: Range<usize>) -> (String, Range<usize>) {
    let inner = &text[selected.clone()];
    let out = format!(
        "{}[{inner}](){}",
        &text[..selected.start],
        &text[selected.end..]
    );
    let caret = if inner.is_empty() {
        selected.start + 1
    } else {
        selected.start + inner.len() + 3
    };
    (out, caret..caret)
}

/// The whole lines the selection touches. A selection ending at the start
/// of a line leaves that line out.
fn block(text: &str, selected: &Range<usize>) -> Range<usize> {
    let start = text[..selected.start].rfind('\n').map_or(0, |i| i + 1);
    let mut end = selected.end;
    if end > selected.start && end > start && text[..end].ends_with('\n') {
        end -= 1;
    }
    let end = text[end..].find('\n').map_or(text.len(), |i| end + i);
    start..end.max(start)
}

fn strip<'a>(line: &'a str, prefix: &str) -> Option<&'a str> {
    line.strip_prefix(prefix)
}

/// The line without its `N. ` number, when it has one.
fn numbered(line: &str) -> Option<&str> {
    let digits = line.bytes().take_while(u8::is_ascii_digit).count();
    (digits > 0)
        .then(|| line[digits..].strip_prefix(". "))
        .flatten()
}

/// Adds `prefix` to every line of the selection's block, or takes it off
/// when every written line already has it.
fn lines(
    text: &str,
    selected: Range<usize>,
    prefix: impl Fn(usize) -> String,
    bare: impl Fn(&str) -> Option<&str>,
) -> (String, Range<usize>) {
    let block = block(text, &selected);
    let body = &text[block.clone()];
    let written: Vec<&str> = body.split('\n').collect();
    let remove = written
        .iter()
        .filter(|line| !line.trim().is_empty())
        .all(|line| bare(line).is_some())
        && written.iter().any(|line| !line.trim().is_empty());
    let mut number = 0;
    let rewritten: Vec<String> = written
        .iter()
        .map(|line| {
            if remove {
                bare(line).unwrap_or(line).to_owned()
            } else if line.trim().is_empty() && written.len() > 1 {
                (*line).to_owned()
            } else {
                number += 1;
                format!("{}{}", prefix(number), bare(line).unwrap_or(line))
            }
        })
        .collect();
    let new_body = rewritten.join("\n");
    let out = format!("{}{new_body}{}", &text[..block.start], &text[block.end..]);
    let range = if selected.is_empty() {
        // The caret keeps its place in the line's words.
        let shift = new_body.len() as isize - body.len() as isize;
        let caret = (selected.start as isize + shift).max(block.start as isize) as usize;
        let caret = caret.min(block.start + new_body.len());
        caret..caret
    } else {
        block.start..block.start + new_body.len()
    };
    (out, range)
}

/// Fences the selection's lines as a code block, or opens an empty one.
fn fence(text: &str, selected: Range<usize>) -> (String, Range<usize>) {
    let block = block(text, &selected);
    let body = &text[block.clone()];
    let out = format!(
        "{}```\n{body}\n```{}",
        &text[..block.start],
        &text[block.end..]
    );
    let inner = block.start + 4;
    (out, inner..inner + body.len())
}

#[cfg(test)]
mod tests;
