//! A finder: a temporary chat started because a search found nothing, to
//! look for what the person meant. The client that searched knows every
//! space, chat, and branch it lists, on computers the agent may not reach,
//! so it hands them over as lines of text, each ending in a link that opens
//! it, in a private file `sheprd-acp` reads and then deletes. A quick
//! question ([`Find::ask`]), in no project, starts the same way.

use crate::MAX_PROMPT_SIZE;
use serde::{Deserialize, Serialize};
use std::fmt::Write as _;

/// The option that names the file to `sheprd-acp`.
pub const FILE_OPTION: &str = "--find-file";
/// The most text [`Find::places`] may hold, in bytes.
pub const MAX_PLACES: usize = 64 * 1024;
/// The most a file may hold: the JSON of both texts, escapes included.
pub const MAX_FILE: usize = 2 * (MAX_PLACES + MAX_PROMPT_SIZE);
/// The most characters one field of a line keeps.
const MAX_FIELD: usize = 120;
/// The most lines a client hands over.
const MAX_LINES: usize = 400;

/// What a finder starts with.
#[derive(Clone, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
pub struct Find {
    /// The first prompt, sent as the person's own; empty when a client
    /// sends it.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub prompt: String,
    /// What the client knows, one [`Place`] a line.
    #[serde(default)]
    pub places: String,
    /// A quick question rather than a search that found nothing: the chat
    /// answers whatever it is, and finds what it names when it asks to.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub ask: bool,
}

impl Find {
    /// Whether both texts are within their bounds.
    pub fn is_valid(&self) -> bool {
        self.places.len() <= MAX_PLACES && self.prompt.len() <= MAX_PROMPT_SIZE
    }
}

/// The first prompt for a search of `query`, as every client words it.
pub fn prompt(query: &str) -> String {
    format!(
        "Find “{}”. I searched Sheprd and nothing matched.",
        one_line(query)
    )
}

/// What a link opens.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Screen<'a> {
    /// A chat or terminal, by its pane.
    Pane(&'a str),
    Workspace(&'a str),
}

/// One thing a search could have found.
#[derive(Clone, Copy, Debug)]
pub struct Place<'a> {
    /// Its name, then whatever else names it, blanks left out.
    pub fields: &'a [&'a str],
    pub screen: Screen<'a>,
    /// The computer it is on, as the client's links name it.
    pub on: &'a str,
}

impl Place<'_> {
    /// `- NAME · … · sheprd://workspace/ID?on=COMPUTER`.
    pub fn line(&self) -> String {
        let mut line = String::from("- ");
        for field in self.fields {
            let field = one_line(field);
            if !field.is_empty() {
                line.push_str(&field);
                line.push_str(" · ");
            }
        }
        let (kind, id) = match self.screen {
            Screen::Pane(id) => ("chat", id),
            Screen::Workspace(id) => ("workspace", id),
        };
        line.push_str("sheprd://");
        line.push_str(kind);
        line.push('/');
        encode(id, &mut line);
        line.push_str("?on=");
        encode(self.on, &mut line);
        line
    }
}

/// What one line of [`Find::places`] says, and the link it ends in; `None`
/// for a line no [`Place`] writes, which may come from anywhere.
pub fn parse(line: &str) -> Option<(&str, &str)> {
    let (about, link) = line.trim().rsplit_once(' ')?;
    let (kind, rest) = link.strip_prefix("sheprd://")?.split_once('/')?;
    let (id, on) = rest.split_once("?on=")?;
    let plain = |text: &str| {
        !text.is_empty()
            && text.bytes().all(|byte| {
                byte.is_ascii_alphanumeric()
                    || matches!(byte, b'-' | b'_' | b'.' | b'~' | b':' | b'%')
            })
    };
    if !matches!(kind, "chat" | "term" | "workspace" | "changes") || !plain(id) || !plain(on) {
        return None;
    }
    let about = about.trim_start_matches("- ").trim_end_matches(" ·");
    Some((if about == "-" { "" } else { about }, link))
}

/// `lines` as [`Find::places`]: as many whole ones as fit, first ones first.
pub fn places(lines: impl IntoIterator<Item = String>) -> String {
    let mut text = String::new();
    for line in lines.into_iter().take(MAX_LINES) {
        if text.len() + line.len() + 1 > MAX_PLACES {
            break;
        }
        text.push_str(&line);
        text.push('\n');
    }
    text
}

/// `text` on one line of at most [`MAX_FIELD`] characters.
fn one_line(text: &str) -> String {
    let text: String = text
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    crate::excerpt::one_line(&text, MAX_FIELD)
}

/// Percent-encodes all but the characters no URL part gives a meaning.
fn encode(text: &str, into: &mut String) {
    for byte in text.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~' | b':') {
            into.push(char::from(byte));
        } else {
            let _ = write!(into, "%{byte:02X}");
        }
    }
}

#[cfg(test)]
mod tests;
