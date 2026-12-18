//! Parsing, normalization, capping, and quoting helpers for `MEMORY.md`.

use sha2::{Digest, Sha256};

/// Maximum number of lines loaded from `MEMORY.md` into a bot's prompt context.
pub const MEMORY_INDEX_LINE_CAP: usize = 120;

/// Target number of durable fact lines in `MEMORY.md` during dreaming tidy-up.
pub const MEMORY_TARGET_FACTS: usize = 60;

/// A single bullet fact line parsed from `MEMORY.md`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FactLine {
    /// Original line without trailing newline.
    pub raw: String,
    /// Optional `YYYY-MM-DD` date prefix.
    pub date: Option<String>,
    /// Fact body text after `- ` and optional date prefix.
    pub text: String,
    /// Normalized deduplication key derived from `text`.
    pub key: String,
}

/// Parse all bullet fact lines (`- ...`) in `MEMORY.md`.
pub fn parse_facts(content: &str) -> Vec<FactLine> {
    let mut facts = Vec::new();
    for line in content.lines() {
        let trimmed = line.trim();
        let Some(rest) = trimmed.strip_prefix("- ") else {
            continue;
        };
        let rest = rest.trim();
        if rest.is_empty() {
            continue;
        }
        let (date, text) = split_date_prefix(rest);
        let key = normalize_key(text);
        if key.is_empty() {
            continue;
        }
        facts.push(FactLine {
            raw: line.trim_end().to_owned(),
            date: date.map(str::to_owned),
            text: text.to_owned(),
            key,
        });
    }
    facts
}

fn split_date_prefix(rest: &str) -> (Option<&str>, &str) {
    let bytes = rest.as_bytes();
    if bytes.len() >= 11
        && bytes[4] == b'-'
        && bytes[7] == b'-'
        && bytes[10].is_ascii_whitespace()
        && bytes[0..4].iter().all(u8::is_ascii_digit)
        && bytes[5..7].iter().all(u8::is_ascii_digit)
        && bytes[8..10].iter().all(u8::is_ascii_digit)
    {
        let date = &rest[0..10];
        let body = rest[10..].trim();
        if !body.is_empty() {
            return (Some(date), body);
        }
    }
    (None, rest)
}

/// Normalize fact text for case- and whitespace-insensitive comparison.
pub fn normalize_key(text: &str) -> String {
    text.split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_ascii_lowercase()
}

/// Short stable hex fingerprint of a text file (used for concurrent-edit detection).
pub fn fingerprint(text: &str) -> String {
    let digest = Sha256::digest(text.as_bytes());
    let mut out = String::with_capacity(16);
    for byte in &digest[..8] {
        use std::fmt::Write as _;
        let _ = write!(out, "{byte:02x}");
    }
    out
}

/// Keep at most `cap` non-empty/total lines from `MEMORY.md` and note how many were omitted.
pub fn cap_memory_index(text: &str, cap: usize) -> String {
    let all: Vec<&str> = text.lines().collect();
    if all.len() <= cap {
        return all.join("\n");
    }
    let omitted = all.len() - cap;
    let mut kept: Vec<String> = all[..cap].iter().map(|line| (*line).to_owned()).collect();
    kept.push(format!(
        "({omitted} more {} in MEMORY.md not loaded)",
        if omitted == 1 { "line" } else { "lines" }
    ));
    kept.join("\n")
}

/// Wrap untrusted/note text in a Markdown fence guaranteed not to collide with its body.
pub fn quote_fenced(text: &str) -> String {
    let mut max_ticks = 2usize;
    for line in text.lines() {
        let trimmed = line.trim_start();
        let ticks = trimmed.bytes().take_while(|&b| b == b'`').count();
        if ticks > max_ticks {
            max_ticks = ticks;
        }
    }
    let fence = "`".repeat(max_ticks + 1);
    format!("{fence}text\n{text}\n{fence}")
}

/// Remove bullet lines matching all whitespace-separated words in `query` (case-insensitive).
/// Returns `(updated_content, removed_lines)`.
pub fn forget_matching_lines(memory: &str, query: &str) -> (String, Vec<String>) {
    let needles: Vec<String> = query
        .split_whitespace()
        .map(str::to_ascii_lowercase)
        .collect();
    if needles.is_empty() {
        return (memory.to_owned(), Vec::new());
    }
    let mut kept = Vec::new();
    let mut removed = Vec::new();
    for line in memory.lines() {
        let trimmed = line.trim();
        let lower = trimmed.to_ascii_lowercase();
        let is_bullet = trimmed.starts_with("- ");
        if is_bullet && needles.iter().all(|needle| lower.contains(needle)) {
            removed.push(line.trim_end().to_owned());
        } else {
            kept.push(line);
        }
    }
    let mut updated = kept.join("\n");
    if !updated.is_empty() && !updated.ends_with('\n') {
        updated.push('\n');
    }
    (updated, removed)
}

/// Count bullet fact lines in `MEMORY.md`.
pub fn count_facts(content: &str) -> usize {
    parse_facts(content).len()
}
