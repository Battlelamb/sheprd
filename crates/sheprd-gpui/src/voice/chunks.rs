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
        let spoken = speakable_in(&text, &mut self.in_code);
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
        while index < text.len() {
            // A directive line, such as `::button[Yes! Open it](url)`, is
            // read whole or not at all: no sentence ends inside it.
            if (index == 0 || text[index - 1] == '\n') && opens_directive(&text[index..]) {
                let offset = text[index..].iter().position(|c| *c == '\n')?;
                index += offset;
                last_sentence = Some(index);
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

/// `text` as a voice should read it: Markdown marks, code, links, and
/// Sheprd's chat markup dropped or replaced by their words.
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) fn speakable(text: &str) -> String {
    speakable_in(text, &mut false)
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

/// `speakable` for a piece of a longer text: `in_code` says whether the
/// text before it left a code block open, and is left as this one does.
fn speakable_in(text: &str, in_code: &mut bool) -> String {
    let raw_lines: Vec<&str> = text.split('\n').collect();
    let mut lines = Vec::new();
    let mut i = 0;
    while i < raw_lines.len() {
        let raw = raw_lines[i];
        let mut line = raw.trim();
        if line.starts_with("```") {
            *in_code = !*in_code;
            i += 1;
            continue;
        }
        if *in_code {
            i += 1;
            continue;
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
}
