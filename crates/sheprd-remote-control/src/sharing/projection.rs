//! An allowlist projection, rebuilt from the host's reduced snapshot. Reconnects
//! therefore use exactly the same filter as live updates, including mutable tools.
//! Older entries are paged on request through the same filter and budget.

use sheprd_chat_protocol::{
    ATTACHED, Change, Cursor, Entry, EntryId, EntryKind, MAX_ATTACHMENTS, Status, Tool,
    ToolContent, Transcript, component,
    sharing::{
        MAX_RESPONSE_BYTES, Update,
        snapshot::{MAX_STATIC_ENTRIES, MAX_STATIC_SNAPSHOT_BYTES},
    },
};

use crate::sharing::{Content, Error, Result, redact};

const MAX_ENTRIES: usize = 256;
const MAX_TEXT: usize = 16 * 1024;
/// Agent messages carrying a `sheprd-luau` component fence need room for the
/// component's full 32 KiB source plus its fence lines so the share viewer can
/// run it intact.
const MAX_COMPONENT_TEXT: usize = component::MAX_SOURCE + 1024;
// Leave room for response framing and a whole update's delta overhead.
const ENTRY_BUDGET: usize = MAX_RESPONSE_BYTES / 2;
/// The live window's public IDs count up from here and older pages count down,
/// well inside the integers a browser's JSON numbers keep exactly.
pub(crate) const FIRST_ID: u64 = 1 << 32;

#[derive(Clone, Debug)]
pub(crate) struct Projection {
    /// Source to public IDs, both ascending: the live window and every older
    /// entry already shared, while the source still holds it.
    ids: Vec<(EntryId, EntryId)>,
    next_id: u64,
    cursor: Cursor,
    transcript: Transcript,
    initialized: bool,
}

impl Projection {
    pub(crate) fn new() -> Self {
        Self {
            ids: Vec::new(),
            next_id: FIRST_ID,
            cursor: Cursor::new_epoch(),
            transcript: Transcript::default(),
            initialized: false,
        }
    }

    pub(crate) fn read(
        &mut self,
        source: &Transcript,
        boundary: Option<EntryId>,
        content: Content,
        resume: Option<Cursor>,
        before: Option<EntryId>,
    ) -> Result<Update> {
        let mut next = self.clone();
        // IDs are only comparable within the view the guest already holds.
        let update = match before {
            Some(before) if next.initialized && resume == Some(next.cursor) => {
                next.page(source, boundary, content, before)?
            }
            _ => next.project(source, boundary, content, resume)?,
        };
        *self = next;
        Ok(update)
    }

    fn project(
        &mut self,
        source: &Transcript,
        boundary: Option<EntryId>,
        content: Content,
        resume: Option<Cursor>,
    ) -> Result<Update> {
        validate(source)?;
        let (selected, truncated) = entries(source, boundary, content)?;
        // An entry that was hidden can become displayable after replacement.
        // Reset rather than inserting a new public ID before an existing one.
        let hidden_revealed = selected.iter().any(|(id, _)| {
            self.ids.last().is_some_and(|(last, _)| id <= last)
                && !self.ids.iter().any(|(old, _)| old == id)
        });
        // The window can also jump past entries never shared, when more
        // arrive between reads than it holds. A guest keeps what it had and
        // pages back from its oldest, so it could never reach them: start a
        // new view, which it pages back through from the new window.
        let skipped = match (self.ids.last(), selected.first()) {
            (Some((last, _)), Some((first, _))) if first > last => source
                .entries
                .iter()
                .filter(|entry| entry.id > *last && entry.id < *first)
                .any(|entry| filter(&entry.kind, content).is_some()),
            _ => false,
        };
        let reset = hidden_revealed || skipped;
        if reset {
            self.ids.clear();
            self.next_id = FIRST_ID;
            self.cursor = Cursor::new_epoch();
            self.initialized = false;
        }
        let previous = self.cursor;
        let mut ids = Vec::new();
        let mut projected = Vec::new();
        for (source_id, kind) in selected {
            let id = match self.ids.iter().find(|(old, _)| *old == source_id) {
                Some((_, public)) => *public,
                None => {
                    let id = EntryId(self.next_id);
                    self.next_id = self.next_id.checked_add(1).ok_or(Error::Limit)?;
                    id
                }
            };
            ids.push((source_id, id));
            projected.push(public(id, kind));
        }
        let transcript = Transcript {
            agent: text(&source.agent, 128),
            entries: projected,
            read_only: true,
            status: match &source.status {
                Status::Starting => Status::Starting,
                Status::Idle => Status::Idle,
                Status::Working => Status::Working,
                Status::Failed { .. } => Status::Failed {
                    message: String::new(),
                    restarts: false,
                },
                Status::Exited { .. } => Status::Exited {
                    message: String::new(),
                    restarts: false,
                },
            },
            truncated,
            ..Transcript::default()
        };
        let changed = !self.initialized || self.transcript != transcript;
        let update = if !changed && resume == Some(self.cursor) {
            Update::Unchanged {
                cursor: self.cursor,
            }
        } else {
            if changed {
                self.cursor.seq = self.cursor.seq.checked_add(1).ok_or(Error::Limit)?;
            }
            let changes = (self.initialized && resume == Some(previous))
                .then(|| delta(&self.transcript, &transcript))
                .flatten();
            match changes {
                Some(changes) => Update::Changes {
                    cursor: self.cursor,
                    changes,
                },
                None => Update::Snapshot {
                    cursor: self.cursor,
                    transcript: Box::new(transcript.clone()),
                },
            }
        };
        // Bound the actual encoding, not only source text lengths. No partial
        // update is published if a future field grows beyond the wire budget.
        if serde_json::to_vec(&update)?.len() > MAX_RESPONSE_BYTES {
            return Err(Error::Limit);
        }
        // Older entries keep their IDs, for pages and a guest that kept them.
        let first = ids.first().map(|(id, _)| *id);
        self.ids.retain(|(id, _)| {
            first.is_none_or(|first| *id < first)
                && source.entries.binary_search_by_key(id, |e| e.id).is_ok()
        });
        self.ids.extend(ids);
        self.transcript = transcript;
        self.initialized = true;
        Ok(update)
    }

    /// The newest shared entries before `before` that fit one response,
    /// oldest first. New ones get IDs below every ID shared so far.
    fn page(
        &mut self,
        source: &Transcript,
        boundary: Option<EntryId>,
        content: Content,
        before: EntryId,
    ) -> Result<Update> {
        validate(source)?;
        let cursor = self.cursor;
        let anchor = match self.ids.iter().find(|(_, id)| *id == before) {
            Some((anchor, _)) => *anchor,
            // The source no longer holds that entry, nor anything older.
            None if self.ids.first().is_none_or(|(_, id)| before < *id) => {
                return Ok(Update::Page {
                    cursor,
                    entries: Vec::new(),
                    more: false,
                });
            }
            None => return Err(Error::Source),
        };
        let mut entries = Vec::new();
        let mut bytes = 0;
        let mut more = false;
        for entry in source.entries.iter().rev().skip_while(|e| e.id >= anchor) {
            if boundary.is_some_and(|boundary| entry.id <= boundary) {
                break;
            }
            let Some(kind) = filter(&entry.kind, content) else {
                continue;
            };
            let known = self.ids.binary_search_by_key(&entry.id, |(id, _)| *id).ok();
            // Revealed between shared entries, it has no ID that keeps order.
            if known.is_none() && self.ids.first().is_some_and(|(id, _)| entry.id > *id) {
                continue;
            }
            let size = serde_json::to_vec(&kind)?.len() + 128;
            if entries.len() == MAX_ENTRIES || bytes + size > ENTRY_BUDGET {
                more = true;
                break;
            }
            bytes += size;
            let id = match known {
                Some(index) => self.ids[index].1,
                None => {
                    let lowest = self.ids.first().map_or(FIRST_ID, |(_, id)| id.0);
                    let id = EntryId(
                        lowest
                            .checked_sub(1)
                            .filter(|id| *id > 0)
                            .ok_or(Error::Limit)?,
                    );
                    self.ids.insert(0, (entry.id, id));
                    id
                }
            };
            entries.push(public(id, kind));
        }
        entries.reverse();
        let update = Update::Page {
            cursor,
            entries,
            more,
        };
        if serde_json::to_vec(&update)?.len() > MAX_RESPONSE_BYTES {
            return Err(Error::Limit);
        }
        Ok(update)
    }
}

/// Every entry a guest could see or page back to, filtered as they are, but
/// without the live view's budget or public IDs: for link-preview cards,
/// which summarize the whole share and never carry IDs.
pub(crate) fn shared(
    source: &Transcript,
    boundary: Option<EntryId>,
    content: Content,
) -> Transcript {
    let entries = source
        .entries
        .iter()
        .filter(|entry| boundary.is_none_or(|boundary| entry.id > boundary))
        .filter_map(|entry| filter(&entry.kind, content).map(|kind| Entry { id: entry.id, kind }))
        .collect();
    Transcript {
        agent: text(&source.agent, 128),
        entries,
        read_only: true,
        status: source.status.clone(),
        ..Transcript::default()
    }
}

/// Allowlist-filtered, bounded transcript for a frozen static snapshot.
/// Assigns fresh sequential public IDs (never source IDs) and keeps the
/// serialized snapshot comfortably below [`MAX_STATIC_SNAPSHOT_BYTES`].
pub(crate) fn static_snapshot(source: &Transcript, content: Content) -> Result<Transcript> {
    validate(source)?;
    // Leave room for StaticSnapshot envelope fields, Transcript metadata, and
    // the 16-byte AEAD tag.
    let budget = MAX_STATIC_SNAPSHOT_BYTES.saturating_sub(4096);
    let mut selected = Vec::new();
    let mut bytes = 0usize;
    let mut truncated = source.truncated;
    for entry in source.entries.iter().rev() {
        let Some(kind) = filter(&entry.kind, content) else {
            continue;
        };
        let size = serde_json::to_vec(&kind)?.len() + 64;
        if selected.len() == MAX_STATIC_ENTRIES || bytes.saturating_add(size) > budget {
            truncated = true;
            break;
        }
        bytes += size;
        selected.push(kind);
    }
    selected.reverse();
    let entries = selected
        .into_iter()
        .enumerate()
        .map(|(index, kind)| public(EntryId((index as u64) + 1), kind))
        .collect();
    Ok(Transcript {
        agent: text(&source.agent, 128),
        entries,
        read_only: true,
        status: match &source.status {
            Status::Starting => Status::Starting,
            Status::Idle => Status::Idle,
            Status::Working => Status::Working,
            Status::Failed { .. } => Status::Failed {
                message: String::new(),
                restarts: false,
            },
            Status::Exited { .. } => Status::Exited {
                message: String::new(),
                restarts: false,
            },
        },
        truncated,
        ..Transcript::default()
    })
}

/// Tool call IDs are the host's; a guest sees one derived from the public ID.
fn public(id: EntryId, kind: EntryKind) -> Entry {
    let kind = match kind {
        EntryKind::Tool(mut tool) => {
            tool.call_id = format!("shared-{}", id.0);
            EntryKind::Tool(tool)
        }
        other => other,
    };
    Entry { id, kind }
}

pub(crate) fn validate(source: &Transcript) -> Result<()> {
    if source
        .entries
        .windows(2)
        .any(|pair| pair[0].id >= pair[1].id)
    {
        return Err(Error::Source);
    }
    Ok(())
}

fn entries(
    source: &Transcript,
    boundary: Option<EntryId>,
    content: Content,
) -> Result<(Vec<(EntryId, EntryKind)>, bool)> {
    let mut selected = Vec::new();
    let mut bytes = 0;
    let mut truncated = source.truncated;
    for entry in source.entries.iter().rev() {
        if boundary.is_some_and(|boundary| entry.id <= boundary) {
            break;
        }
        let Some(kind) = filter(&entry.kind, content) else {
            continue;
        };
        let size = serde_json::to_vec(&kind)?.len() + 128;
        if selected.len() == MAX_ENTRIES || bytes + size > ENTRY_BUDGET {
            truncated = true;
            break;
        }
        bytes += size;
        selected.push((entry.id, kind));
    }
    selected.reverse();
    Ok((selected, truncated))
}

fn filter(kind: &EntryKind, content: Content) -> Option<EntryKind> {
    match kind {
        EntryKind::User {
            text: original,
            files,
            ..
        } => {
            if *files > MAX_ATTACHMENTS {
                return None;
            }
            let mut body = original.as_str();
            for _ in 0..*files {
                let (rest, attachment) = body.rsplit_once('\n').unwrap_or(("", body));
                if !attachment.starts_with(ATTACHED) {
                    return None;
                }
                body = rest;
            }
            Some(EntryKind::User {
                guest: None,
                text: text(body, MAX_TEXT),
                files: 0,
                note: None,
            })
        }
        EntryKind::Agent { text: body } => {
            let redacted = redact::private_fields(body);
            let limit = if has_luau_component_fence(&redacted) {
                MAX_COMPONENT_TEXT
            } else {
                MAX_TEXT
            };
            Some(EntryKind::Agent {
                text: text(&redacted, limit),
            })
        }
        EntryKind::Tool(tool) if content.tools => {
            let mut remaining = MAX_TEXT;
            let mut visible = Vec::new();
            for item in &tool.content {
                if remaining == 0 || visible.len() == 16 {
                    break;
                }
                if let ToolContent::Text { text: body } = item {
                    let body = text(body, remaining);
                    remaining = remaining.saturating_sub(body.len());
                    visible.push(ToolContent::Text { text: body });
                }
            }
            Some(EntryKind::Tool(Tool {
                call_id: String::new(),
                content: visible,
                kind: tool.kind,
                locations: Vec::new(),
                parent: None,
                started_ms: None,
                status: tool.status,
                title: text(&tool.title, 256),
            }))
        }
        // Explicit exclusions, so a new content variant requires a decision.
        EntryKind::Thought { .. }
        | EntryKind::Image { .. }
        | EntryKind::Tool(_)
        | EntryKind::Turn(_)
        | EntryKind::Notice { .. }
        | EntryKind::Handoff(_) => None,
    }
}

fn has_luau_component_fence(body: &str) -> bool {
    body.lines().any(|line| {
        let trimmed = line.trim_start_matches(' ');
        let Some(mark) = trimmed.chars().next().filter(|c| *c == '`' || *c == '~') else {
            return false;
        };
        let count = trimmed.chars().take_while(|c| *c == mark).count();
        count >= 3
            && trimmed[count..]
                .split_whitespace()
                .next()
                .is_some_and(|lang| lang.eq_ignore_ascii_case(component::FENCE))
    })
}

fn text(value: &str, limit: usize) -> String {
    if value.len() <= limit {
        return value.to_owned();
    }
    let end = value.floor_char_boundary(limit.saturating_sub(3));
    format!("{}…", &value[..end])
}

fn delta(old: &Transcript, new: &Transcript) -> Option<Vec<Change>> {
    if old.agent != new.agent || old.truncated != new.truncated {
        return None;
    }
    let before = new.entries.first().map(|e| e.id);
    let retained: Vec<_> = old
        .entries
        .iter()
        .filter(|e| before.is_some_and(|id| e.id >= id))
        .collect();
    // Removal in the middle or reordering requires a replacement snapshot.
    if retained.len() > new.entries.len()
        || retained.iter().zip(&new.entries).any(|(a, b)| a.id != b.id)
    {
        return None;
    }
    let mut changes = Vec::new();
    if retained.len() < old.entries.len() {
        let before = before.or_else(|| {
            old.entries
                .last()
                .and_then(|e| e.id.0.checked_add(1).map(EntryId))
        })?;
        changes.push(Change::Truncate { before });
        // The common reducer marks truncation; don't let it diverge from the snapshot.
        if !new.truncated {
            return None;
        }
    }
    for (index, entry) in new.entries.iter().enumerate() {
        match retained.get(index) {
            Some(old) if **old != *entry => changes.push(Change::Replace {
                entry: entry.clone(),
            }),
            None => changes.push(Change::Push {
                entry: entry.clone(),
            }),
            _ => {}
        }
    }
    if old.status != new.status {
        changes.push(Change::Status {
            status: new.status.clone(),
        });
    }
    Some(changes)
}
