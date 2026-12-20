//! Cuts an answer that is still arriving into pieces to read aloud, so
//! speech starts with the first sentence instead of the whole answer. The
//! first piece is one sentence, for a quick start; later ones gather
//! sentences up to a paragraph, so each request carries enough to sound
//! natural and the next one is fetched while this one plays. A port of the
//! phone's `SpeechChunks`.
use regex::Regex;
use std::sync::LazyLock;

/// How much text, in characters, the pieces after the first gather.
pub(crate) const GATHER: usize = 220;
/// The longest a piece grows without a sentence end, as a run-on list
/// would, before it is cut at a space.
pub(crate) const LONGEST: usize = 600;

#[derive(Debug, Default)]
pub(crate) struct SpeechChunks {
    /// How much of the answer was handed out, in characters.
    taken: usize,
    given: usize,
    /// Whether the text taken so far ended inside a code block, which a
    /// piece cut at a blank line in it leaves open for the next.
    in_code: bool,
    /// Whether the text taken so far ended inside a Markdown pipe table, so
    /// remaining rows of a long table stay unread across piece boundaries.
    in_table: bool,
}

impl SpeechChunks {
    /// The pieces now complete in `answer`, the whole text so far. Text
    /// that replaces what was taken rather than following it starts over
    /// from where it differs.
    pub(crate) fn next(&mut self, answer: &str) -> Vec<String> {
        let characters: Vec<char> = answer.chars().collect();
        self.taken = self.taken.min(characters.len());
        let mut pieces = Vec::new();
        while let Some(end) = self.cut(&characters, self.taken) {
            self.push(&characters[self.taken..end], &mut pieces);
            self.taken = end;
        }
        pieces
    }

    /// The rest of `answer` once it is complete.
    pub(crate) fn finish(&mut self, answer: &str) -> Vec<String> {
        let mut pieces = self.next(answer);
        let characters: Vec<char> = answer.chars().collect();
        if self.taken < characters.len() {
            self.push(&characters[self.taken..], &mut pieces);
            self.taken = characters.len();
        }
        pieces
    }

    fn push(&mut self, text: &[char], pieces: &mut Vec<String>) {
        let text: String = text.iter().collect();
        let spoken = speakable_in(&text, &mut self.in_code, &mut self.in_table);
        if !spoken.is_empty() {
            pieces.push(spoken);
            self.given += 1;
        }
    }

    /// Where the piece starting at `start` ends, when it is complete.
    fn cut(&self, text: &[char], start: usize) -> Option<usize> {
        let want = if self.given == 0 { 1 } else { GATHER };
        let mut last_sentence = None;
        let mut index = start;
        let mut table_start: Option<usize> = None;
        let mut table_rows = 0usize;
        while index < text.len() {
            let at_line_start = index == 0 || text[index - 1] == '\n';
            // A directive line, such as `::button[Yes! Open it](url)`, is
            // read whole or not at all: no sentence ends inside it.
            if at_line_start && opens_directive(&text[index..]) {
                let offset = text[index..].iter().position(|c| *c == '\n')?;
                index += offset;
                last_sentence = Some(index);
                table_start = None;
                table_rows = 0;
            } else if at_line_start && slice_is_table_line(&text[index..]) {
                // Keep table rows whole so sentence punctuation inside cells
                // cannot split a table across pieces and leak pipe rows.
                let offset = text[index..].iter().position(|c| *c == '\n')?;
                let block_start = *table_start.get_or_insert(index);
                let row_end = index + offset + 1;
                table_rows += 1;
                if row_end - start >= LONGEST {
                    // Flush earlier prose before a long table so its header
                    // and separator stay together in the next piece.
                    if block_start > start {
                        return Some(block_start);
                    }
                    if self.in_table || table_rows >= 2 {
                        return Some(row_end);
                    }
                }
                if text.get(row_end) == Some(&'\n') {
                    return Some(row_end + 1);
                }
                index = row_end;
                continue;
            } else if at_line_start {
                table_start = None;
                table_rows = 0;
            }
            let character = text[index];
            // A blank line ends a paragraph: always a place to stop.
            if character == '\n' && text.get(index + 1) == Some(&'\n') {
                return Some(index + 2);
            }
            if matches!(character, '.' | '!' | '?') {
                let next = index + 1;
                // A sentence ends where a space or a new line follows, not in
                // "v1.2" or "e.g.x"; the end of the text may not be the end
                // of the sentence yet.
                if matches!(text.get(next), Some(' ' | '\n')) {
                    last_sentence = Some(next);
                    if next - start >= want {
                        return Some(next);
                    }
                }
            }
            if index - start >= LONGEST {
                if let Some(end) = last_sentence {
                    return Some(end);
                }
                if let Some(space) = text[start..=index].iter().rposition(|c| *c == ' ')
                    && space > 0
                {
                    return Some(start + space);
                }
                return Some(index);
            }
            index += 1;
        }
        None
    }
}

/// Whether `line` starts with a directive: `::`, indented by three spaces
/// at most.
fn opens_directive(line: &[char]) -> bool {
    let indent = line.iter().take(4).take_while(|c| **c == ' ').count();
    indent <= 3 && line[indent..].starts_with(&[':', ':'])
}

/// Whether the line starting at `rest` is a bounded Markdown pipe-table row.
/// A single line without a newline past `LONGEST` is treated as normal text so
/// it cannot stall streaming or grow past provider limits.
fn slice_is_table_line(rest: &[char]) -> bool {
    let end = rest.iter().position(|c| *c == '\n').unwrap_or(rest.len());
    if end == 0 || end >= LONGEST {
        return false;
    }
    let line: String = rest[..end].iter().collect();
    is_table_line(&line)
}

/// `text` as a voice should read it: Markdown marks, code, links, and
/// Sheprd's chat markup dropped or replaced by their words.
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) fn speakable(text: &str) -> String {
    speakable_in(text, &mut false, &mut false)
}

static LINK: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"!?\[([^\]]*)\]\([^)]*\)").ok());
static MARKUP: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r":[a-z]+\[([^\]]*)\]").ok());
static URL: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"https?://\S+").ok());
static EMPHASIS: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"(^|\s)[*_]([^*_]+)[*_](\s|$|[.,!?])").ok());
static SPACE: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"\s+").ok());

/// Replaces every match of a fixed pattern; a pattern that failed to
/// compile, which the tests rule out, leaves the text as it is.
fn replace(text: String, pattern: &Option<Regex>, with: &str) -> String {
    match pattern {
        Some(pattern) => pattern.replace_all(&text, with).into_owned(),
        None => text,
    }
}

/// Whether `line` looks like a Markdown pipe-table row.
fn is_table_line(line: &str) -> bool {
    let trimmed = line.trim();
    if trimmed.is_empty() {
        return false;
    }
    trimmed.starts_with('|')
        || trimmed.chars().filter(|&c| c == '|').count() >= 2
        || is_table_separator(trimmed)
}

/// Whether `line` is a Markdown table separator row (`|---|---|` or `---+---`).
fn is_table_separator(line: &str) -> bool {
    let trimmed = line.trim();
    if trimmed.is_empty() {
        return false;
    }
    let inner = trimmed.strip_prefix('|').unwrap_or(trimmed);
    let inner = inner.strip_suffix('|').unwrap_or(inner);
    if !inner.is_empty()
        && inner.contains('-')
        && inner.split('|').all(|cell| {
            let c = cell.trim();
            !c.is_empty() && c.chars().all(|ch| ch == '-' || ch == ':')
        })
    {
        return true;
    }
    trimmed.contains('+')
        && trimmed.contains('-')
        && trimmed.split('+').all(|cell| {
            let c = cell.trim();
            !c.is_empty() && c.chars().all(|ch| ch == '-' || ch == ':')
        })
}

/// `speakable` for a piece of a longer text: `in_code` and `in_table` say
/// whether the text before it left a code block or Markdown pipe table open,
/// and are left as this one does.
fn speakable_in(text: &str, in_code: &mut bool, in_table: &mut bool) -> String {
    let body = text.strip_suffix('\n').unwrap_or(text);
    let raw_lines: Vec<&str> = body.split('\n').collect();
    let mut lines = Vec::new();
    let mut i = 0;
    while i < raw_lines.len() {
        let raw = raw_lines[i];
        let mut line = raw.trim();
        if line.starts_with("```") {
            *in_code = !*in_code;
            *in_table = false;
            i += 1;
            continue;
        }
        if *in_code {
            i += 1;
            continue;
        }
        if *in_table {
            if is_table_line(raw) {
                i += 1;
                continue;
            }
            *in_table = false;
        }
        // Skip Markdown pipe tables (consecutive pipe rows containing a
        // separator row) so TTS never reads pipes and alignment dashes aloud.
        if is_table_line(raw) {
            let start = i;
            while i < raw_lines.len() && is_table_line(raw_lines[i]) {
                i += 1;
            }
            let block = &raw_lines[start..i];
            if block.len() >= 2 && block.iter().any(|row| is_table_separator(row)) {
                if i == raw_lines.len() {
                    *in_table = true;
                }
                continue;
            }
            i = start;
        }
        i += 1;
        // An action button reads as its label.
        if let Some(button) = sheprd_chat_protocol::action_button::button_line(raw) {
            lines.push(button.label);
            continue;
        }
        // Code is for reading, and markup blocks (:::modal, ::wizz) are for
        // the screen; a `::next` suggestion is for a phone's button.
        if line.starts_with("::") {
            continue;
        }
        line = line.trim_start_matches(['#', '>']).trim();
        for marker in ["- ", "* ", "+ "] {
            line = line.strip_prefix(marker).unwrap_or(line);
        }
        if let Some(dot) = line.find('.')
            && dot > 0
            && line[..dot].bytes().all(|b| b.is_ascii_digit())
            && line[dot + 1..].starts_with(' ')
        {
            line = &line[dot + 2..];
        }
        if !line.is_empty() {
            lines.push(line);
        }
    }
    let mut spoken = lines.join(" ");
    // [words](target) and ![words](target) read as their words.
    spoken = replace(spoken, &LINK, "$1");
    // :big[words] and the like read as their words.
    spoken = replace(spoken, &MARKUP, "$1");
    spoken = replace(spoken, &URL, "the link in the chat");
    for mark in ["**", "__", "`", "~~"] {
        spoken = spoken.replace(mark, "");
    }
    // Without look-ahead a match takes the space after it, which the next
    // emphasis may start from: repeat until nothing changes. Each pass that
    // changes the text shortens it, so this ends.
    loop {
        let next = replace(spoken.clone(), &EMPHASIS, "$1$2$3");
        if next == spoken {
            break;
        }
        spoken = next;
    }
    spoken = replace(spoken, &SPACE, " ");
    spoken.trim().to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn patterns_compile() {
        for pattern in [&LINK, &MARKUP, &URL, &EMPHASIS, &SPACE] {
            assert!(pattern.is_some());
        }
    }

    #[test]
    fn the_first_sentence_goes_as_soon_as_it_ends() {
        let mut chunks = SpeechChunks::default();
        assert_eq!(chunks.next("Almost. Lint"), ["Almost."]);
        // The sentence may not be over at the end of the text.
        assert!(chunks.next("Almost. Lint passed").is_empty());
        assert_eq!(chunks.finish("Almost. Lint passed"), ["Lint passed"]);
    }

    #[test]
    fn a_button_line_is_never_cut_at_its_labels_sentence_end() {
        let reply = "::button[Yes! Open it](https://x.test)";
        let mut chunks = SpeechChunks::default();
        assert!(chunks.next(reply).is_empty());
        assert_eq!(chunks.finish(reply), ["Yes! Open it"]);
        let reply = "Done. ::not a cut\n::button[Yes! Open it](https://x.test)\nNext. More";
        let mut chunks = SpeechChunks::default();
        let mut pieces = chunks.next(reply);
        pieces.extend(chunks.finish(reply));
        assert_eq!(pieces.concat().matches("Open it").count(), 1, "{pieces:?}");
        assert!(!pieces.concat().contains("]("), "{pieces:?}");
    }

    #[test]
    fn later_pieces_gather_sentences_up_to_a_paragraph() {
        let mut chunks = SpeechChunks::default();
        let first = "Yes. ".to_owned();
        assert_eq!(chunks.next(&first), ["Yes."]);
        let short = first + "One thing. Two things. ";
        assert!(chunks.next(&short).is_empty());
        let paragraph = short + "Three.\n\nNext part";
        assert_eq!(chunks.next(&paragraph), ["One thing. Two things. Three."]);
        let long = paragraph + &" word word word.".repeat(20) + " ";
        let pieces = chunks.next(&long);
        assert_eq!(pieces.len(), 1);
        assert!(pieces[0].starts_with("Next part word"));
        assert!(pieces[0].chars().count() >= GATHER);
    }

    #[test]
    fn numbers_and_versions_are_not_sentence_ends() {
        let mut chunks = SpeechChunks::default();
        assert!(chunks.next("Version 1.2 is out").is_empty());
        assert_eq!(
            chunks.next("Version 1.2 is out. Then"),
            ["Version 1.2 is out."]
        );
    }

    #[test]
    fn a_run_on_is_cut_at_a_space() {
        let mut chunks = SpeechChunks::default();
        chunks.next("Hi. ");
        let pieces = chunks.next(&("Hi. ".to_owned() + &"word ".repeat(200)));
        assert!(!pieces.is_empty());
        assert!(
            pieces
                .iter()
                .all(|p| p.chars().count() <= LONGEST + 1 && !p.ends_with("wor"))
        );
    }

    #[test]
    fn markdown_reads_as_words() {
        assert_eq!(
            speakable("## Done\n- **Lint** passed, see [the PR](https://x.y/1)."),
            "Done Lint passed, see the PR."
        );
        assert_eq!(
            speakable("Run this:\n```sh\nrm -rf x\n```\nThen `just ci`."),
            "Run this: Then just ci."
        );
        assert_eq!(speakable("Tests :big[pass].\n::confetti"), "Tests pass.");
        assert_eq!(
            speakable("Tests pass.\n::next Commit and open a PR"),
            "Tests pass."
        );
        assert_eq!(
            speakable("Ready.\n::button[Install with OTA](https://x.y/ota)"),
            "Ready. Install with OTA"
        );
        assert_eq!(speakable("1. First\n2. Second"), "First Second");
        assert_eq!(
            speakable("Open https://example.com/a now."),
            "Open the link in the chat now."
        );
        assert_eq!(speakable("```\ncode only\n```"), "");
        assert_eq!(speakable("It *is* _really_ fine."), "It is really fine.");
        assert_eq!(
            speakable("Summary:\n| Name | Status |\n| --- | --- |\n| CI | Pass |\nAll green."),
            "Summary: All green."
        );
    }

    #[test]
    fn replaced_text_starts_from_where_it_stands() {
        let mut chunks = SpeechChunks::default();
        assert_eq!(
            chunks.next("A long first sentence here. "),
            ["A long first sentence here."]
        );
        // Shorter text than was taken: nothing is said twice or lost.
        assert!(chunks.next("Short").is_empty());
        assert!(chunks.finish("Short").is_empty());
    }

    #[test]
    fn a_code_block_cut_at_a_blank_line_stays_unread() {
        let mut chunks = SpeechChunks::default();
        let answer = "Here is the fix. Read it in the chat.\n\n```swift\nlet a = 1.\n\nlet b = 2. \n```\n\nIt passes the tests. ";
        let mut pieces = chunks.next(answer);
        pieces.extend(chunks.finish(&(answer.to_owned() + "Done.")));
        let spoken = pieces.join(" ");
        assert!(!spoken.contains("let"));
        assert!(spoken.contains("Read it in the chat."));
        assert!(spoken.contains("It passes the tests."));
        assert!(spoken.ends_with("Done."));
    }

    #[test]
    fn long_and_streamed_tables_stay_unread_across_chunks() {
        let mut answer = String::from("Intro sentence.\n| Item | Notes |\n| --- | --- |\n");
        for row in 1..=25 {
            answer.push_str(&format!(
                "| Row {row} | First sentence. Second sentence! Still in cell {row}? |\n"
            ));
        }
        answer.push_str("All green.");
        assert!(answer.chars().count() > LONGEST * 2);

        // Streamed whole through SpeechChunks.
        let mut chunks = SpeechChunks::default();
        let mut pieces = chunks.next(&answer);
        pieces.extend(chunks.finish(&answer));
        assert_eq!(pieces, ["Intro sentence.", "All green."]);

        // Streamed incrementally a character at a time.
        let mut streamed = SpeechChunks::default();
        let mut streamed_pieces = Vec::new();
        let mut so_far = String::new();
        for ch in answer.chars() {
            so_far.push(ch);
            streamed_pieces.extend(streamed.next(&so_far));
        }
        streamed_pieces.extend(streamed.finish(&so_far));
        assert_eq!(streamed_pieces, ["Intro sentence.", "All green."]);
    }

    #[test]
    fn piped_prose_and_run_on_piped_lines_still_stream() {
        let mut chunks = SpeechChunks::default();
        assert_eq!(chunks.next("Use a | b. Next sentence. "), ["Use a | b."]);
        assert_eq!(
            chunks.finish("Use a | b. Next sentence. "),
            ["Next sentence."]
        );

        let mut chunks = SpeechChunks::default();
        let long_piped = format!("| {}", "word ".repeat(200));
        let pieces = chunks.next(&long_piped);
        assert!(!pieces.is_empty());
        assert!(
            pieces
                .iter()
                .all(|piece| piece.chars().count() <= LONGEST + 1)
        );
    }
}
