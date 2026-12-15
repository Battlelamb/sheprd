//! Projects native session records into bounded, redacted events and the
//! session's metadata. One [`Parser`] follows one file; its state is saved
//! with the file's cursor, so the next scan continues where this one stopped.
//!
//! Records are data: links, tool calls, and paths in them are never run or
//! followed. A record that does not parse is skipped, never an error, since
//! agents append partial or newer records.

use crate::{
    model::{Event, EventKind},
    redact::Redactor,
    usage::{MAX_MODEL, Speed, Tokens, Usage},
};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sheprd_client::herdr::AgentKind;

mod claude;
mod codex;
mod pi;

/// The longest event text kept, in bytes. The full text stays in the
/// agent's own file on its host.
pub(crate) const MAX_TEXT: usize = 4096;
/// The longest title kept, in bytes.
const MAX_TITLE: usize = 160;
/// The longest identifier, model, branch, or version kept, in bytes.
const MAX_FIELD: usize = 512;
/// The most events one record yields; `seq` leaves room for exactly these.
pub(crate) const BLOCKS: i64 = 64;

/// What is known about a session so far.
#[derive(Clone, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
pub(crate) struct Meta {
    pub native_id: Option<String>,
    pub title: Option<String>,
    pub model: Option<String>,
    pub cwd: Option<String>,
    pub branch: Option<String>,
    pub agent_version: Option<String>,
    pub started_at: Option<i64>,
    pub updated_at: Option<i64>,
    pub tokens_in: i64,
    pub tokens_out: i64,
}

/// One file's parser and what it has learned.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub(crate) struct Parser {
    pub meta: Meta,
    /// Claude writes one record per content block of a message, each with
    /// the message's usage; usage counts once per message.
    last_message: Option<String>,
    /// Codex reports cumulative totals; each reply's usage is the change.
    #[serde(default)]
    codex_total: Option<Tokens>,
}

impl Parser {
    pub(crate) fn new() -> Self {
        Self {
            meta: Meta::default(),
            last_message: None,
            codex_total: None,
        }
    }

    /// [`Self::read`] without the usage, for tests of events and metadata.
    #[cfg(test)]
    pub(crate) fn record(
        &mut self,
        agent: AgentKind,
        offset: u64,
        line: &str,
        redactor: &Redactor,
        events: &mut Vec<Event>,
    ) {
        self.read(agent, offset, line, redactor, events, &mut Vec::new());
    }

    /// Reads the record that starts at byte `offset` of the file, appending
    /// its events to `events` and what its model reply used to `usage`.
    pub(crate) fn read(
        &mut self,
        agent: AgentKind,
        offset: u64,
        line: &str,
        redactor: &Redactor,
        events: &mut Vec<Event>,
        usage: &mut Vec<Usage>,
    ) {
        let Ok(record) = serde_json::from_str::<Value>(line) else {
            return;
        };
        let mut out = Out {
            base: i64::try_from(offset).unwrap_or(i64::MAX / BLOCKS) * BLOCKS,
            at: string(&record, "timestamp").and_then(millis),
            redactor,
            events,
            count: 0,
            usage,
            used: 0,
        };
        if let Some(at) = out.at {
            self.meta.started_at = Some(self.meta.started_at.map_or(at, |s| s.min(at)));
            self.meta.updated_at = Some(self.meta.updated_at.map_or(at, |u| u.max(at)));
        }
        match agent {
            AgentKind::Claude => self.claude(&record, &mut out),
            AgentKind::Codex => self.codex(&record, &mut out),
            AgentKind::Pi | AgentKind::Omp => self.pi(&record, &mut out),
            _ => {}
        }
    }

    /// Takes `text`, the first prompt, as the title when none is known.
    fn title_from(&mut self, text: &str, redactor: &Redactor) {
        if self.meta.title.is_some() {
            return;
        }
        let line = text.lines().map(str::trim).find(|line| !line.is_empty());
        if let Some(line) = line.filter(|line| !line.starts_with('<')) {
            self.meta.title = Some(bounded(&redactor.redact(line), MAX_TITLE));
        }
    }
}

/// Where a record's events go, with the record's time and `seq` base.
struct Out<'a> {
    base: i64,
    at: Option<i64>,
    redactor: &'a Redactor,
    events: &'a mut Vec<Event>,
    count: i64,
    usage: &'a mut Vec<Usage>,
    used: i64,
}

impl Out<'_> {
    fn push(&mut self, kind: EventKind, tool: Option<&str>, text: &str) {
        if self.count >= BLOCKS || (text.trim().is_empty() && tool.is_none()) {
            return;
        }
        self.events.push(Event {
            seq: self.base + self.count,
            at: self.at,
            kind,
            tool: tool.map(|tool| bounded(tool, MAX_FIELD)),
            text: bounded(&self.redactor.redact(text), MAX_TEXT),
        });
        self.count += 1;
    }

    /// Pushes a `ToolCall` event, redacting structured inputs once and keeping
    /// target file paths at the front before truncating payloads over `MAX_TEXT`.
    fn push_tool_call(&mut self, tool: Option<&str>, input: &Value) {
        let text = tool_input_text(tool, input, self.redactor);
        if self.count >= BLOCKS || (text.trim().is_empty() && tool.is_none()) {
            return;
        }
        self.events.push(Event {
            seq: self.base + self.count,
            at: self.at,
            kind: EventKind::ToolCall,
            tool: tool.map(|tool| bounded(tool, MAX_FIELD)),
            text: bounded(&text, MAX_TEXT),
        });
        self.count += 1;
    }

    /// Keeps what one model reply used. A record without a time, or a reply
    /// that used nothing, is not counted.
    fn used(&mut self, model: Option<&str>, speed: Speed, tokens: Tokens) {
        let tokens = tokens.clamped();
        let Some(at) = self.at else { return };
        if tokens.is_empty() || self.used >= BLOCKS {
            return;
        }
        self.usage.push(Usage {
            seq: self.base + self.used,
            at,
            model: bounded(model.unwrap_or("unknown"), MAX_MODEL),
            speed,
            tokens,
        });
        self.used += 1;
    }
}

fn string<'a>(value: &'a Value, key: &str) -> Option<&'a str> {
    value.get(key)?.as_str().filter(|value| !value.is_empty())
}

fn field(value: &Value, key: &str) -> Option<String> {
    string(value, key).map(|value| bounded(value, MAX_FIELD))
}

fn int(value: &Value, key: &str) -> i64 {
    value.get(key).and_then(Value::as_i64).unwrap_or_default()
}

/// Unix milliseconds of an RFC 3339 time.
fn millis(text: &str) -> Option<i64> {
    chrono::DateTime::parse_from_rfc3339(text)
        .ok()
        .map(|time| time.timestamp_millis())
}

/// Formats a tool call's input after redaction, preserving edited file paths
/// ahead of large body fields (`content`, `new_string`, `patch`) when the
/// serialized payload exceeds [`MAX_TEXT`].
fn tool_input_text(tool: Option<&str>, value: &Value, redactor: &Redactor) -> String {
    match value {
        Value::String(raw) => {
            if raw.trim_start().starts_with('{')
                && let Ok(mut parsed @ Value::Object(_)) = serde_json::from_str::<Value>(raw)
            {
                redactor.json(&mut parsed, 0);
                return format_tool_object(&parsed);
            }
            let redacted = redactor.redact(raw);
            if redacted.len() > MAX_TEXT
                && tool.is_some_and(|name| name.eq_ignore_ascii_case("apply_patch"))
            {
                return bounded(&preserve_patch_headers(&redacted), MAX_TEXT);
            }
            bounded(&redacted, MAX_TEXT)
        }
        Value::Object(_) => {
            let mut clean = value.clone();
            redactor.json(&mut clean, 0);
            format_tool_object(&clean)
        }
        other => text_of(other, redactor),
    }
}

fn format_tool_object(value: &Value) -> String {
    let compact = value.to_string();
    if compact.len() <= MAX_TEXT {
        return compact;
    }
    let Some(map) = value.as_object() else {
        return bounded(&compact, MAX_TEXT);
    };
    const PATH_KEYS: [&str; 4] = ["file_path", "notebook_path", "TargetFile", "path"];
    let mut out = String::from("{");
    let mut first = true;
    let push_kv = |out: &mut String, first: &mut bool, key: &str, val: &str| {
        if !*first {
            out.push(',');
        }
        *first = false;
        if let Ok(encoded_key) = serde_json::to_string(key) {
            out.push_str(&encoded_key);
            out.push(':');
            out.push_str(val);
        }
    };
    for key in PATH_KEYS {
        if let Some(val) = map.get(key) {
            push_kv(&mut out, &mut first, key, &val.to_string());
        }
    }
    if let Some(Value::Array(edits)) = map.get("edits") {
        // Keep every edit's target path before large diff bodies so MultiEdit
        // never drops later files past MAX_TEXT.
        let mut edit_paths = Vec::new();
        for edit in edits {
            for key in ["file_path", "path"] {
                if let Some(path) = edit.get(key).and_then(Value::as_str) {
                    let entry = serde_json::json!({ key: path }).to_string();
                    if !edit_paths.contains(&entry) {
                        edit_paths.push(entry);
                    }
                }
            }
        }
        if !edit_paths.is_empty() {
            push_kv(
                &mut out,
                &mut first,
                "edits",
                &format!("[{}]", edit_paths.join(",")),
            );
        }
    }
    for (key, val) in map {
        if PATH_KEYS.contains(&key.as_str()) || key == "edits" {
            continue;
        }
        if matches!(key.as_str(), "patch" | "input")
            && let Some(text) = val.as_str()
            && text.len() > MAX_TEXT
        {
            let preserved = preserve_patch_headers(text);
            if let Ok(encoded) = serde_json::to_string(&preserved) {
                push_kv(&mut out, &mut first, key, &encoded);
                continue;
            }
        }
        push_kv(&mut out, &mut first, key, &val.to_string());
        if out.len() >= MAX_TEXT {
            break;
        }
    }
    out.push('}');
    bounded(&out, MAX_TEXT)
}

fn preserve_patch_headers(patch: &str) -> String {
    let mut headers = Vec::new();
    for line in patch.lines() {
        let is_header = line.starts_with("*** Update File: ")
            || line.starts_with("*** Add File: ")
            || line.starts_with("*** Delete File: ")
            || line.starts_with("*** Move to: ");
        if is_header && !headers.contains(&line) {
            headers.push(line);
        }
    }
    if headers.is_empty() {
        return patch.to_owned();
    }
    format!("{}\n{patch}", headers.join("\n"))
}

/// The text of a tool's input or output: strings as they are, text blocks
/// joined, anything else as compact JSON.
fn text_of(value: &Value, redactor: &Redactor) -> String {
    match value {
        Value::String(text) => bounded(&redactor.redact(text), MAX_TEXT),
        Value::Array(blocks) => {
            let mut text = String::new();
            for block in blocks.iter().take(BLOCKS as usize) {
                let part = string(block, "text")
                    .map_or_else(|| text_of(block, redactor), |text| redactor.redact(text));
                if !text.is_empty() {
                    text.push('\n');
                }
                text.push_str(&part);
                if text.len() >= MAX_TEXT {
                    break;
                }
            }
            bounded(&text, MAX_TEXT)
        }
        Value::Null => String::new(),
        other => {
            let mut clean = other.clone();
            redactor.json(&mut clean, 0);
            bounded(&clean.to_string(), MAX_TEXT)
        }
    }
}

/// `text` without NUL characters, which replication refuses, cut to at most
/// `max` bytes on a character boundary.
pub(crate) fn bounded(text: &str, max: usize) -> String {
    if text.contains('\0') {
        return bounded(&text.replace('\0', ""), max);
    }
    if text.len() <= max {
        return text.to_owned();
    }
    let mut end = max;
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    text[..end].to_owned()
}
