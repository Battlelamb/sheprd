//! A move is fenced by the same private thread directory and writer lock as
//! restore. The wire can only ask ACP to re-read this decision, never set it.
use crate::{
    Entry, EntryId, EntryKind, Status, Transcript,
    thread::{Error, ThreadId},
};
use serde::{Deserialize, Serialize};
use std::{
    fs, io,
    path::{Path, PathBuf},
};
use uuid::Uuid;

#[derive(Serialize, Deserialize, Clone, Debug)]
pub enum Fence {
    Preparing {
        job: Uuid,
        last: EntryId,
    },
    Moved {
        job: Uuid,
        target: String,
        pane: String,
        confirmed: bool,
    },
    Receiving {
        job: Uuid,
        history: Vec<Entry>,
    },
    /// Activated, but still waiting for the first local prompt. Retain
    /// quoted context across a restart until the provider accepts it.
    Arrived {
        job: Uuid,
        history: Vec<Entry>,
    },
}

pub fn path(dir: &Path, id: ThreadId) -> PathBuf {
    dir.join(format!("{id}.move"))
}

pub fn read(dir: &Path, id: ThreadId) -> Result<Option<Fence>, Error> {
    match crate::private::read_up_to(&path(dir, id), 1024 * 1024) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        data => Ok(Some(serde_json::from_slice(&data?)?)),
    }
}

pub fn store(dir: &Path, id: ThreadId, fence: Option<&Fence>) -> Result<(), Error> {
    if let Some(value) = fence {
        crate::private::write(dir, &path(dir, id), &serde_json::to_vec(value)?)?;
    } else {
        fs::remove_file(path(dir, id))?;
    }
    #[cfg(unix)]
    fs::File::open(dir)?.sync_all()?;
    Ok(())
}

pub fn idle(t: &Transcript) -> bool {
    t.status == Status::Idle
        && t.turn.is_none()
        && t.permissions.is_empty()
        && t.auth.is_none()
        && t.queued.is_empty()
        && t.still_running() == 0
        && t.delegation.is_none()
        && t.thread.is_some()
}

/// Only text which the user actually saw. No prompt notes, tools, images,
/// attachment paths or guest prompts. Keep whole messages within both caps.
pub fn excerpt(entries: &[Entry]) -> (usize, Vec<Entry>) {
    let mut messages = entries
        .iter()
        .filter_map(|e| {
            let kind = match &e.kind {
                EntryKind::User {
                    text,
                    files,
                    guest: None,
                    ..
                } => {
                    let mut text = text.as_str();
                    for _ in 0..*files {
                        let (before, _) = text.rsplit_once('\n')?;
                        text = before;
                    }
                    EntryKind::User {
                        text: text.to_owned(),
                        files: 0,
                        guest: None,
                        note: None,
                    }
                }
                EntryKind::Agent { text } => EntryKind::Agent { text: text.clone() },
                _ => return None,
            };
            Some(Entry { id: e.id, kind })
        })
        .collect::<Vec<_>>();
    let total = messages.len();
    let mut left = crate::handoff::BUDGET - 1024;
    let mut take = |e: &Entry| {
        let len = match &e.kind {
            EntryKind::User { text, .. } | EntryKind::Agent { text } => {
                text.len() + text.matches('\n').count() * crate::handoff::QUOTED.len()
            }
            _ => return false,
        };
        if len == 0 || len > crate::handoff::ENTRY_CAP - 64 || len + 64 > left {
            return false;
        }
        left -= len + 64;
        true
    };
    let first = messages
        .iter()
        .position(|e| matches!(e.kind, EntryKind::User { .. }))
        .map(|i| messages.remove(i))
        .filter(&mut take);
    let mut selected: Vec<_> = messages.into_iter().rev().filter(take).take(127).collect();
    selected.extend(first);
    selected.sort_by_key(|e| e.id);
    (total, selected)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn history_filters_private_context_and_keeps_the_first_prompt() {
        let mut entries = vec![
            Entry {
                id: EntryId(1),
                kind: EntryKind::User {
                    text: "hello\n/private/attachment".into(),
                    files: 1,
                    note: Some("private".into()),
                    guest: None,
                },
            },
            Entry {
                id: EntryId(2),
                kind: EntryKind::Thought {
                    text: "private".into(),
                },
            },
        ];
        for id in 3..100 {
            entries.push(Entry {
                id: EntryId(id),
                kind: EntryKind::Agent {
                    text: "x".repeat(2048),
                },
            });
        }
        let (total, history) = excerpt(&entries);
        assert_eq!(total, 98);
        assert!(history.len() < total);
        assert_eq!(history[0].id, EntryId(1));
        assert_eq!(history.last().map(|e| e.id), Some(EntryId(99)));
        assert!(!format!("{history:?}").contains("private"));
    }
}
