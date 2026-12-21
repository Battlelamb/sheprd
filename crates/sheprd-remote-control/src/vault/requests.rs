//! The secret requests waiting in this computer's chats: each `:::secret`
//! block (`docs/rich-chat.md`) with no receipt after it, and each `sheprd
//! modal secret` card Sheprd has open for one.

use super::{now_secs, receipts::Note};
use crate::{
    control::vault::{CommandRequest, Request, Source},
    push::directives::prose,
    web::State,
};
use sha2::{Digest as _, Sha256};
use sheprd_chat_protocol::{EntryKind, Transcript};
use sheprd_credentials::writer::{self, Destination};
use std::{fmt::Write as _, time::Instant};

/// The most requests listed; the rest wait until some are answered.
const MAX_PENDING: usize = 64;
/// The longest title and reason sent, in characters.
const MAX_TITLE: usize = 120;
const MAX_REASON: usize = 1000;

/// A request and what the daemon needs to answer it.
pub(crate) struct Pending {
    pub(crate) wire: Request,
    pub(crate) destination: Destination,
}

/// A `:::secret` block as an agent wrote it, its key and destination valid.
#[derive(Debug, PartialEq, Eq)]
struct Block {
    title: String,
    key: String,
    dest: String,
    destination: Destination,
    reason: String,
}

/// A block no receipt answers, by the entry it is in and its place there.
#[derive(Debug, PartialEq, Eq)]
struct Open {
    entry: u64,
    index: usize,
    block: Block,
}

/// Every request waiting for an answer. Reads whole transcripts: blocking.
pub(crate) fn pending(state: &State) -> Vec<Pending> {
    let checkouts = &state.lending.checkouts;
    checkouts.want();
    let repositories = checkouts.current();
    let layout = state.hub.layout();
    let commands = state.vault.commands.open(Instant::now());
    let mut pending = Vec::new();
    for workspace in &layout.workspaces {
        // A folder inside WSL is not this computer's to write.
        if crate::hub::in_wsl(&workspace.id) {
            continue;
        }
        let worktree = workspace.checkout_folder();
        let repository = worktree
            .and_then(|cwd| repositories.get(cwd))
            .and_then(|checkout| checkout.origin.as_ref())
            .map(|origin| format!("https://{}/{}/{}", origin.host, origin.owner, origin.repo));
        for row in &workspace.chats {
            let Some(chat) = state.hub.chat(&row.pane) else {
                continue;
            };
            // The receipt goes into the chat, so it must be reachable.
            if !chat.summary().connected {
                continue;
            }
            let endpoint = row.endpoint.to_string();
            let blocks = chat.read(open).into_iter().map(|open| {
                let id = id(&[&row.pane, &endpoint], open.entry, open.index);
                (id, open.block, Source::Chat)
            });
            // A viewer's transcript takes no receipt.
            let writable = !chat.read(|transcript| transcript.read_only);
            let commands = commands
                .iter()
                .filter(|command| writable && command.endpoint == row.endpoint)
                .filter_map(|command| Some((command.id.clone(), run(command)?, Source::Command)));
            for (id, block, source) in blocks.chain(commands) {
                if state.vault.is_answered(&id) {
                    continue;
                }
                let Block {
                    title,
                    key,
                    dest,
                    destination,
                    reason,
                } = block;
                pending.push(Pending {
                    wire: Request {
                        id,
                        pane: row.pane.clone(),
                        // Phones derive the delivery target from this field.
                        workspace: (destination != Destination::Env).then(|| workspace.id.clone()),
                        computer: state.computer.clone(),
                        worktree: worktree.map(str::to_owned),
                        repository: repository.clone(),
                        key,
                        dest,
                        title,
                        reason,
                        source,
                        created: 0,
                    },
                    destination,
                });
            }
        }
    }
    pending.truncate(MAX_PENDING);
    let ids: Vec<String> = pending.iter().map(|one| one.wire.id.clone()).collect();
    for (one, created) in pending
        .iter_mut()
        .zip(state.vault.first_seen(&ids, now_secs()))
    {
        one.wire.created = created;
    }
    pending
}

/// Where a request whose secret was written stands in its chat.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Standing {
    /// Its receipt is in the transcript, or the agent asked anew.
    Answered,
    /// The chat cannot be reached now.
    Away,
    /// The chat closed, or another runs in its pane.
    Gone,
    /// The chat still waits for the receipt.
    Open,
}

impl Standing {
    /// For a chat not known to be caught up: one that seems to wait may
    /// have its receipt already.
    pub(super) fn unless_open(self) -> Self {
        if self == Self::Open { Self::Away } else { self }
    }
}

/// How the request `note` answers stands in its chat.
pub(super) fn standing(state: &State, note: &Note) -> Standing {
    let pane = note.pane.as_str();
    let layout = state.hub.layout();
    let Some((_, row)) = layout.chat(pane) else {
        // Nothing is listed while Herdr itself is away.
        return if layout.connected {
            Standing::Gone
        } else {
            Standing::Away
        };
    };
    let Some(chat) = state.hub.chat(pane).filter(|chat| chat.summary().connected) else {
        return Standing::Away;
    };
    let endpoint = row.endpoint.to_string();
    let waits = match &note.command {
        None => chat
            .read(open)
            .iter()
            .any(|open| id(&[pane, &endpoint], open.entry, open.index) == note.request),
        Some(command) if command.endpoint != endpoint => return Standing::Gone,
        Some(command) => !chat.read(|transcript| command.told(transcript)),
    };
    if waits {
        Standing::Open
    } else {
        Standing::Answered
    }
}

/// The blocks of `transcript` nothing answered yet. Asking again for the
/// same key and destination replaces the earlier block.
fn open(transcript: &Transcript) -> Vec<Open> {
    let mut open: Vec<Open> = Vec::new();
    // Only the chat's own agent terminal answers a viewer's transcript.
    if transcript.read_only {
        return open;
    }
    let answer = |open: &mut Vec<Open>, text: &str| {
        open.retain(|one| !writer::is_receipt_for(text, &one.block.key, &one.block.destination));
    };
    for entry in &transcript.entries {
        match &entry.kind {
            EntryKind::Agent { text } if text.contains(":::secret") => {
                for (index, block) in blocks(text).into_iter().enumerate() {
                    open.retain(|one| {
                        one.block.key != block.key || one.block.destination != block.destination
                    });
                    open.push(Open {
                        entry: entry.id.0,
                        index,
                        block,
                    });
                }
            }
            EntryKind::User { text, .. } => answer(&mut open, text),
            _ => {}
        }
    }
    // A receipt sent while the agent works waits here first.
    for queued in &transcript.queued {
        answer(&mut open, &queued.text);
    }
    open
}

/// What `sheprd modal secret` asked, if its key and destination are valid.
fn run(command: &CommandRequest) -> Option<Block> {
    writer::validate_key(&command.key).ok()?;
    Some(Block {
        title: clip(&command.title, MAX_TITLE),
        key: command.key.clone(),
        dest: command.dest.clone(),
        destination: writer::parse_destination(&command.dest).ok()?,
        reason: clip(command.reason.trim(), MAX_REASON),
    })
}

/// The closed `:::secret` blocks of `text`, outside code, that name a valid
/// key and destination.
fn blocks(text: &str) -> Vec<Block> {
    let mut blocks = Vec::new();
    let mut inside: Option<(&str, Vec<&str>)> = None;
    for (line, is_prose) in prose(text) {
        match &mut inside {
            Some((title, lines)) => {
                if is_prose && fence(line) == Some("") {
                    blocks.extend(block(title, lines));
                    inside = None;
                } else {
                    lines.push(line);
                }
            }
            None if is_prose => {
                inside = fence(line)
                    .and_then(|rest| rest.strip_prefix("secret"))
                    .filter(|title| title.is_empty() || title.starts_with(char::is_whitespace))
                    .map(|title| (title.trim(), Vec::new()));
            }
            None => {}
        }
    }
    blocks
}

/// What follows `:::` on a line indented by three spaces at most.
fn fence(line: &str) -> Option<&str> {
    let trimmed = line.trim_start_matches(' ');
    if line.len() - trimmed.len() > 3 {
        return None;
    }
    trimmed.strip_prefix(":::").map(str::trim_end)
}

/// The block's headers, then the agent's reason, as the desktop card reads
/// them.
fn block(title: &str, lines: &[&str]) -> Option<Block> {
    let (mut key, mut dest) = ("", "");
    let mut reason = Vec::new();
    for line in lines {
        let trimmed = line.trim();
        if reason.iter().all(|line: &&str| line.trim().is_empty())
            && let Some((name, value)) = trimmed.split_once(':')
        {
            match name.trim() {
                "key" => {
                    key = value.trim();
                    continue;
                }
                "dest" => {
                    dest = value.trim();
                    continue;
                }
                // Headers other blocks and the desktop take.
                "scope" | "spaces" | "cue" | "auto_clear" | "save_keychain" => continue,
                _ => {}
            }
        }
        reason.push(*line);
    }
    writer::validate_key(key).ok()?;
    let destination = writer::parse_destination(dest).ok()?;
    let title = if title.is_empty() {
        format!("Provide {key}")
    } else {
        clip(title, MAX_TITLE)
    };
    Some(Block {
        title,
        key: key.to_owned(),
        dest: dest.to_owned(),
        destination,
        reason: clip(reason.join("\n").trim(), MAX_REASON),
    })
}

fn clip(text: &str, limit: usize) -> String {
    text.chars().take(limit).collect()
}

/// A request's id: the same each time its block is read, and no other's.
fn id(chat: &[&str], entry: u64, index: usize) -> String {
    let mut hash = Sha256::new();
    for part in chat {
        hash.update(part.as_bytes());
        hash.update([0]);
    }
    hash.update(entry.to_le_bytes());
    hash.update((index as u64).to_le_bytes());
    hash.finalize()[..8]
        .iter()
        .fold("rq-".to_owned(), |mut id, byte| {
            let _ = write!(id, "{byte:02x}");
            id
        })
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests;
