//! Slim initial tail snapshots, lazy content-addressed image stripping, and
//! bounded on-demand media lookup for `sheprd-acp` sessions and mirrors.

use std::{
    collections::{HashMap, VecDeque},
    time::{Duration, Instant},
};

use sheprd_chat_protocol::{
    Change, CommandId, Entry, EntryId, EntryKind, Image, MAX_IMAGE_DATA, Rejection, ServerMessage,
    ToolContent, Transcript,
    thread::{MAX_HISTORY_PAGE_BYTES, MAX_HISTORY_PAGE_ENTRIES, MAX_HISTORY_PAGE_MEDIA},
    valid_media_id,
};

use super::{ConnId, MAX_ENTRIES, Session, Update};

/// Most total base64 bytes kept in the in-memory media lookup cache.
const MAX_INDEX_BYTES: usize = 32 * 1024 * 1024;
/// Most distinct images kept in the in-memory media lookup cache.
const MAX_INDEX_ITEMS: usize = 256;
/// Most live `media_id -> EntryId` hints remembered so evicted images in the
/// live transcript can always be fetched by exact entry ID without scanning.
/// Exceeds `MAX_ENTRIES` (2,000) so even an all-image transcript never evicts
/// a still-live image location.
const MAX_LIVE_LOCATIONS: usize = 8192;
/// Most disk-sourced `media_id -> EntryId` hints remembered so evicted
/// historical images can still be fetched directly by byte offset.
const MAX_DISK_LOCATIONS: usize = 4096;
/// Sliding window for per-connection `Command::LoadMedia` rate limiting.
const LOAD_MEDIA_WINDOW: Duration = Duration::from_secs(1);
/// Most `Command::LoadMedia` requests answered per connection per window.
pub(crate) const MAX_LOAD_MEDIA_PER_WINDOW: usize = 64;

/// Per-connection sliding-window budget for `Command::LoadMedia`.
#[derive(Debug, Default)]
pub(crate) struct MediaBudget {
    recent: VecDeque<Instant>,
}

impl MediaBudget {
    pub(crate) fn allow(&mut self, now: Instant) -> bool {
        while self
            .recent
            .front()
            .is_some_and(|t| now.saturating_duration_since(*t) >= LOAD_MEDIA_WINDOW)
        {
            self.recent.pop_front();
        }
        if self.recent.len() >= MAX_LOAD_MEDIA_PER_WINDOW {
            return false;
        }
        self.recent.push_back(now);
        true
    }
}

/// Per-connection opt-in capabilities negotiated in `ClientMessage::Hello`.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(crate) struct ClientCaps {
    /// Maximum most-recent entries sent in an initial `ServerMessage::Snapshot`;
    /// 0 means legacy full in-memory transcript.
    pub initial_tail: u32,
    /// Whether this client accepts stripped lazy image refs (`data: ""`,
    /// `id: Some(sha256)`) and fetches bytes via `Command::LoadMedia`.
    pub lazy_media: bool,
}

/// Bounded in-memory index of images referenced by the session, keyed by
/// lowercase hex SHA-256 of their decoded bytes.
#[derive(Debug, Default)]
pub(crate) struct MediaIndex {
    bytes: usize,
    disk_entries: HashMap<String, EntryId>,
    disk_order: VecDeque<String>,
    entries: HashMap<String, Image>,
    live_entries: HashMap<String, EntryId>,
    order: VecDeque<String>,
}

impl MediaIndex {
    /// Retain the lightweight location hints used by resolve_media. A lazy
    /// reference may outlive its source, so only discard recoverable copies.
    pub(super) fn release_cached_images(&mut self, live: &Transcript, kept: bool) {
        self.entries.retain(|id, cached| {
            // A failed thread write drops the reader but leaves disk hints.
            if kept && self.disk_entries.contains_key(id) {
                return false;
            }
            // A tool update can replace an image at the same entry ID.
            // Compare inline bytes without decoding or hashing them again.
            let Some(entry) = self
                .live_entries
                .get(id)
                .and_then(|entry_id| live.entry(*entry_id))
            else {
                return true;
            };
            match &entry.kind {
                EntryKind::Image { image, .. } => image.data != cached.data,
                EntryKind::Tool(tool) => !tool.content.iter().any(|content| {
                    matches!(content, ToolContent::Image { image } if image.data == cached.data)
                }),
                _ => true,
            }
        });
        self.order.retain(|id| self.entries.contains_key(id));
        self.bytes = self.entries.values().map(|image| image.data.len()).sum();
    }

    /// Whether `media_id` is already tracked in `live_entries` or there is
    /// room to record a new live location without evicting any existing live ID.
    fn can_track_live(&self, media_id: &str) -> bool {
        self.live_entries.contains_key(media_id) || self.live_entries.len() < MAX_LIVE_LOCATIONS
    }

    /// Indexes `image` (when it carries valid inline base64) and returns its
    /// lightweight lazy reference. For live entries (`disk_id.is_none()`),
    /// leaves the image inline if `live_entries` is already at capacity with
    /// distinct live IDs so no stripped live image can ever become unreachable.
    fn index_and_strip(
        &mut self,
        image: &Image,
        entry_id: EntryId,
        disk_id: Option<EntryId>,
    ) -> Option<Image> {
        if image.is_lazy() {
            if let Some(media_id) = image.id.clone() {
                match disk_id {
                    Some(disk_id) => self.record_disk(media_id, disk_id),
                    None => self.record_live(media_id, entry_id),
                }
            }
            return Some(image.clone());
        }
        let (id, byte_len) = image.content_meta()?;
        if disk_id.is_none() && !self.can_track_live(&id) {
            return None;
        }
        let mut stored = image.clone();
        stored.id = Some(id.clone());
        stored.byte_len = Some(byte_len);
        self.insert_full(id.clone(), stored);
        match disk_id {
            Some(disk_id) => self.record_disk(id.clone(), disk_id),
            None => self.record_live(id.clone(), entry_id),
        }
        Image::lazy_ref(image.kind, id, Some(byte_len))
    }

    /// Inserts an already-identified full image, evicting oldest entries to
    /// stay within [`MAX_INDEX_BYTES`] and [`MAX_INDEX_ITEMS`].
    pub(crate) fn insert_full(&mut self, id: String, image: Image) {
        if !valid_media_id(&id) || !image.validate_inline() {
            return;
        }
        if self.entries.contains_key(&id) {
            return;
        }
        let size = image.data.len();
        if size > MAX_INDEX_BYTES {
            return;
        }
        while (self.entries.len() >= MAX_INDEX_ITEMS || self.bytes + size > MAX_INDEX_BYTES)
            && let Some(oldest) = self.order.pop_front()
        {
            if let Some(evicted) = self.entries.remove(&oldest) {
                self.bytes = self.bytes.saturating_sub(evicted.data.len());
            }
        }
        self.bytes += size;
        self.order.push_back(id.clone());
        self.entries.insert(id, image);
    }

    /// Looks up a cached full image by validated SHA-256 content ID.
    pub(crate) fn get(&self, media_id: &str) -> Option<Image> {
        if !valid_media_id(media_id) {
            return None;
        }
        self.entries.get(media_id).cloned()
    }

    /// Remembers which live in-memory entry holds `media_id` so it can be
    /// fetched by exact entry ID if evicted from RAM without scanning.
    /// Never evicts an existing live entry; callers check `can_track_live`
    /// before stripping new images.
    pub(crate) fn record_live(&mut self, media_id: String, entry_id: EntryId) {
        if !valid_media_id(&media_id) {
            return;
        }
        if let Some(existing) = self.live_entries.get_mut(&media_id) {
            *existing = entry_id;
            return;
        }
        if self.live_entries.len() < MAX_LIVE_LOCATIONS {
            self.live_entries.insert(media_id, entry_id);
        }
    }

    /// Drops live location hints for entries strictly older than `before`
    /// (called on `Change::Truncate`), promoting them to `disk_entries` when
    /// `disk_id` returns their saved thread ID so recently truncated images
    /// remain fetchable from disk.
    pub(crate) fn prune_live_before(
        &mut self,
        before: EntryId,
        mut disk_id: impl FnMut(EntryId) -> Option<EntryId>,
    ) {
        let mut truncated = Vec::new();
        self.live_entries.retain(|media_id, entry_id| {
            if *entry_id < before {
                truncated.push((media_id.clone(), *entry_id));
                false
            } else {
                true
            }
        });
        for (media_id, entry_id) in truncated {
            if let Some(saved) = disk_id(entry_id) {
                self.record_disk(media_id, saved);
            }
        }
    }

    /// Clears all live entry hints after a mirror epoch rewrite replaces the
    /// live transcript with a new entry set.
    pub(crate) fn clear_live(&mut self) {
        self.live_entries.clear();
    }

    pub(crate) fn live_entry(&self, media_id: &str) -> Option<EntryId> {
        if !valid_media_id(media_id) {
            return None;
        }
        self.live_entries.get(media_id).copied()
    }

    /// Remembers which on-disk thread entry holds `media_id` so it can be
    /// re-read by offset if evicted from RAM.
    pub(crate) fn record_disk(&mut self, media_id: String, entry_id: EntryId) {
        if !valid_media_id(&media_id) || self.disk_entries.contains_key(&media_id) {
            return;
        }
        if self.disk_entries.len() >= MAX_DISK_LOCATIONS
            && let Some(oldest) = self.disk_order.pop_front()
        {
            self.disk_entries.remove(&oldest);
        }
        self.disk_order.push_back(media_id.clone());
        self.disk_entries.insert(media_id, entry_id);
    }

    pub(crate) fn disk_entry(&self, media_id: &str) -> Option<EntryId> {
        if !valid_media_id(media_id) {
            return None;
        }
        self.disk_entries.get(media_id).copied()
    }

    /// Strips every inline image inside `entry` to a lazy reference, indexing
    /// the original bytes for later `LoadMedia` queries.
    pub(crate) fn strip_entry(&mut self, entry: &mut Entry, disk_id: Option<EntryId>) {
        let entry_id = entry.id;
        match &mut entry.kind {
            EntryKind::Image { image, .. } => {
                if let Some(lazy) = self.index_and_strip(image, entry_id, disk_id) {
                    *image = lazy;
                }
            }
            EntryKind::Tool(tool) => {
                for content in &mut tool.content {
                    if let ToolContent::Image { image } = content
                        && let Some(lazy) = self.index_and_strip(image, entry_id, disk_id)
                    {
                        *image = lazy;
                    }
                }
            }
            _ => {}
        }
    }

    /// Strips every inline image in `entries` in place.
    pub(crate) fn strip_entries(&mut self, entries: &mut [Entry]) {
        for entry in entries {
            self.strip_entry(entry, None);
        }
    }

    /// Strips every inline image in `transcript` in place.
    pub(crate) fn strip_transcript(&mut self, transcript: &mut Transcript) {
        self.strip_entries(&mut transcript.entries);
    }

    /// Strips any inline images in `change`, returning whether any image existed.
    pub(crate) fn strip_change(&mut self, change: &mut Change) {
        match change {
            Change::Push { entry } | Change::Replace { entry } => self.strip_entry(entry, None),
            _ => {}
        }
    }
}

/// Looks up a full inline image matching `media_id` inside the single entry
/// with `entry_id` in sorted `entries` (O(log N) lookup, no full-transcript scan).
pub(crate) fn find_in_entries_by_id(
    entries: &[Entry],
    entry_id: EntryId,
    media_id: &str,
) -> Option<Image> {
    if !valid_media_id(media_id) {
        return None;
    }
    let idx = entries.binary_search_by_key(&entry_id, |e| e.id).ok()?;
    find_in_entry(&entries[idx], media_id)
}

/// Searches a small slice of entries (e.g. a single disk-loaded entry) for a
/// full inline image matching `media_id`.
fn find_in_entries(entries: &[Entry], media_id: &str) -> Option<Image> {
    if !valid_media_id(media_id) {
        return None;
    }
    for entry in entries.iter().rev() {
        if let Some(image) = find_in_entry(entry, media_id) {
            return Some(image);
        }
    }
    None
}

fn find_in_entry(entry: &Entry, media_id: &str) -> Option<Image> {
    let matches_id = |image: &Image| -> Option<Image> {
        if !image.validate_inline() {
            return None;
        }
        let (id, byte_len) = image.content_meta()?;
        if id != media_id {
            return None;
        }
        let mut full = image.clone();
        full.id = Some(id);
        full.byte_len = Some(byte_len);
        Some(full)
    };
    match &entry.kind {
        EntryKind::Image { image, .. } => matches_id(image),
        EntryKind::Tool(tool) => tool.content.iter().find_map(|content| match content {
            ToolContent::Image { image } => matches_id(image),
            _ => None,
        }),
        _ => None,
    }
}

/// Whether `change` carries any image payload that lazy clients need stripped.
pub(crate) fn change_has_image(change: &Change) -> bool {
    let (Change::Push { entry } | Change::Replace { entry }) = change else {
        return false;
    };
    match &entry.kind {
        EntryKind::Image { .. } => true,
        EntryKind::Tool(tool) => tool
            .content
            .iter()
            .any(|content| matches!(content, ToolContent::Image { .. })),
        _ => false,
    }
}

/// Whether `change` mutates an entry strictly older than `floor`.
pub(crate) fn change_entry_below(change: &Change, floor: EntryId) -> bool {
    match change {
        Change::Replace { entry } => entry.id < floor,
        Change::Append { id, .. } => *id < floor,
        _ => false,
    }
}

/// Builds a snapshot of `transcript` limited to its most recent `initial_tail`
/// entries (when `initial_tail > 0` and older entries exist). Returns the
/// snapshot and the oldest entry id included when slicing occurred.
pub(crate) fn tail_snapshot(
    transcript: &Transcript,
    initial_tail: u32,
) -> (Transcript, Option<EntryId>) {
    if initial_tail == 0 {
        return (transcript.clone(), None);
    }
    let keep = (initial_tail as usize).clamp(1, MAX_ENTRIES);
    if transcript.entries.len() <= keep {
        return (transcript.clone(), None);
    }
    let start = transcript.entries.len() - keep;
    let mut slim = Transcript {
        activities: transcript.activities.clone(),
        agent: transcript.agent.clone(),
        prompt_delivery_v1: transcript.prompt_delivery_v1,
        auth: transcript.auth.clone(),
        auto_accept: transcript.auto_accept,
        briefs: transcript.briefs.clone(),
        clients: transcript.clients,
        commands: transcript.commands.clone(),
        creator: transcript.creator.clone(),
        delegation: transcript.delegation.clone(),
        draft: transcript.draft.clone(),
        entries: transcript.entries[start..].to_vec(),
        harnesses: transcript.harnesses.clone(),
        inbox: transcript.inbox,
        modes: transcript.modes.clone(),
        options: transcript.options.clone(),
        permissions: transcript.permissions.clone(),
        plan: transcript.plan.clone(),
        pull_requests: transcript.pull_requests.clone(),
        queued: transcript.queued.clone(),
        rail_panels: transcript.rail_panels.clone(),
        read_only: transcript.read_only,
        service: transcript.service,
        session: transcript.session.clone(),
        status: transcript.status.clone(),
        thread: transcript.thread.clone(),
        truncated: true,
        turn: transcript.turn,
        usage: transcript.usage.clone(),
        worktree_rail_panels: transcript.worktree_rail_panels.clone(),
        rail_tabs: transcript.rail_tabs.clone(),
    };
    let floor = slim.entries.first().map(|entry| entry.id);
    slim.truncated = true;
    (slim, floor)
}

/// Result of paging backward through in-memory entries strictly before `before`.
pub(crate) struct MemoryPage {
    pub entries: Vec<Entry>,
    pub has_more: bool,
    pub media_bytes: usize,
    pub text_bytes: usize,
}

/// Pages backward from `entries` strictly older than `before`, bounded by
/// `limit` (clamped to [`MAX_HISTORY_PAGE_ENTRIES`]), text bytes, and media
/// bytes. Always makes forward progress when any entry exists before `before`.
pub(crate) fn page_memory(
    entries: &[Entry],
    before: EntryId,
    limit: u32,
    lazy_media: bool,
) -> MemoryPage {
    let cap = if limit == 0 {
        MAX_HISTORY_PAGE_ENTRIES
    } else {
        (limit as usize).min(MAX_HISTORY_PAGE_ENTRIES)
    };
    let end = entries.partition_point(|entry| entry.id < before);
    let mut taken = Vec::new();
    let mut text = 0usize;
    let mut media = 0usize;
    let mut has_more = false;
    for entry in entries[..end].iter().rev() {
        let entry_text = super::entry_size(entry);
        let entry_media = if lazy_media {
            0
        } else {
            super::entry_media(entry)
        };
        if !taken.is_empty()
            && (taken.len() >= cap
                || text.saturating_add(entry_text) > MAX_HISTORY_PAGE_BYTES
                || media.saturating_add(entry_media) > MAX_HISTORY_PAGE_MEDIA)
        {
            has_more = true;
            break;
        }
        text = text.saturating_add(entry_text);
        media = media.saturating_add(entry_media);
        taken.push(entry.clone());
    }
    taken.reverse();
    MemoryPage {
        entries: taken,
        has_more,
        media_bytes: media,
        text_bytes: text,
    }
}

impl<R: FnMut(Update)> Session<R> {
    /// Fans `change` out to every subscriber, stripping images for `lazy_media`
    /// subscribers and replacing out-of-window mutations with a no-op cursor
    /// advance for slim-tail subscribers.
    pub(super) fn fan_out_change(&mut self, change: &Change) {
        let cursor = self.cursor();
        let has_lazy = self.subscribers.iter().any(|s| s.caps.lazy_media);
        let stripped = (has_lazy && change_has_image(change)).then(|| {
            let mut stripped = change.clone();
            self.media.strip_change(&mut stripped);
            ServerMessage::Change {
                change: stripped,
                cursor,
            }
        });
        let full = ServerMessage::Change {
            change: change.clone(),
            cursor,
        };
        let clients_noop = ServerMessage::Change {
            change: Change::Clients {
                count: self.remote_clients(),
            },
            cursor,
        };
        self.subscribers.retain(|subscriber| {
            let message = if subscriber
                .floor
                .is_some_and(|floor| change_entry_below(change, floor))
            {
                &clients_noop
            } else if subscriber.caps.lazy_media {
                stripped.as_ref().unwrap_or(&full)
            } else {
                &full
            };
            subscriber.outbox.try_send(message.clone()).is_ok()
        });
    }

    /// Answers `Command::LoadMedia` for `conn` when `conn` opted into
    /// `Hello::lazy_media` and is within its per-connection rate budget.
    pub(super) fn load_media(&mut self, conn: ConnId, id: CommandId, media_id: String) {
        let Some(subscriber) = self.subscribers.iter_mut().find(|s| s.conn == conn) else {
            return;
        };
        if !subscriber.caps.lazy_media {
            self.send_to(
                conn,
                ServerMessage::Ack {
                    id,
                    rejected: Some(Rejection::Unsupported),
                },
            );
            return;
        }
        if !subscriber.media_budget.allow(Instant::now()) {
            self.send_to(
                conn,
                ServerMessage::Ack {
                    id,
                    rejected: Some(Rejection::Other),
                },
            );
            return;
        }
        let image = self
            .resolve_media(&media_id)
            .filter(|image| image.validate_inline() && image.data.len() <= MAX_IMAGE_DATA);
        self.send_to(
            conn,
            ServerMessage::Media {
                id,
                media_id,
                image,
            },
        );
        self.send_to(conn, ServerMessage::Ack { id, rejected: None });
    }

    fn resolve_media(&mut self, media_id: &str) -> Option<Image> {
        if !valid_media_id(media_id) {
            return None;
        }
        if let Some(image) = self.media.get(media_id) {
            return Some(image);
        }
        if let Some(entry_id) = self.media.live_entry(media_id) {
            if let Some(image) = find_in_entries_by_id(&self.transcript.entries, entry_id, media_id)
            {
                self.media.insert_full(media_id.to_owned(), image.clone());
                return Some(image);
            }
            // The entry may have been truncated to disk after being stripped.
            if let Some(keep) = self.keep.as_mut() {
                let saved_id = keep.saved_id(entry_id);
                if let Some(entries) = keep.read_saved_entries(&[saved_id])
                    && let Some(image) = find_in_entries(&entries, media_id)
                {
                    self.media.insert_full(media_id.to_owned(), image.clone());
                    return Some(image);
                }
            }
        }
        let disk_entry = self.media.disk_entry(media_id)?;
        let entries = self.keep.as_mut()?.read_saved_entries(&[disk_entry])?;
        let image = find_in_entries(&entries, media_id)?;
        self.media.insert_full(media_id.to_owned(), image.clone());
        Some(image)
    }

    pub(super) fn subscriber_lazy_media(&self, conn: ConnId) -> bool {
        self.subscribers
            .iter()
            .find(|subscriber| subscriber.conn == conn)
            .is_some_and(|subscriber| subscriber.caps.lazy_media)
    }

    /// Updates a slim-tail subscriber's known entry floor after serving older
    /// entries via `LoadHistory`.
    pub(super) fn advance_subscriber_floor(
        &mut self,
        conn: ConnId,
        oldest_sent: Option<EntryId>,
        has_more: bool,
    ) {
        let Some(subscriber) = self.subscribers.iter_mut().find(|s| s.conn == conn) else {
            return;
        };
        if !has_more {
            subscriber.floor = None;
        } else if let (Some(floor), Some(oldest)) = (&mut subscriber.floor, oldest_sent) {
            *floor = (*floor).min(oldest);
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;
    use base64::Engine as _;
    use sheprd_chat_protocol::Author;

    #[test]
    fn live_location_map_keeps_over_1100_distinct_images_reachable_after_ram_eviction() {
        let mut transcript = Transcript::new("Claude");
        let mut expected_ids = Vec::with_capacity(1100);
        for i in 1u64..=1100 {
            let bytes = format!("img-{i:04}-payload").into_bytes();
            let b64 = base64::engine::general_purpose::STANDARD.encode(&bytes);
            let image = Image::new("image/png", b64).expect("valid base64");
            let (media_id, _) = image.content_meta().expect("content meta");
            expected_ids.push((EntryId(i), media_id, image.data.clone()));
            transcript.entries.push(Entry {
                id: EntryId(i),
                kind: EntryKind::Image {
                    author: Author::Agent,
                    image,
                    caption: None,
                },
            });
        }

        let mut index = MediaIndex::default();
        let mut stripped = transcript.clone();
        index.strip_transcript(&mut stripped);

        // The first image was evicted from the 256-item RAM cache, yet its
        // live entry location remains tracked and resolves in O(log N).
        let (first_entry, first_id, first_data) = &expected_ids[0];
        assert!(index.get(first_id).is_none());
        assert_eq!(index.live_entry(first_id), Some(*first_entry));
        let resolved = find_in_entries_by_id(&transcript.entries, *first_entry, first_id)
            .expect("evicted live image must still resolve via live_entries");
        assert_eq!(resolved.data, *first_data);

        // Truncating older entries frees their live slots and promotes them to disk hints.
        index.prune_live_before(EntryId(500), Some);
        assert!(index.live_entry(first_id).is_none());
        assert_eq!(index.disk_entry(first_id), Some(*first_entry));
        assert_eq!(index.live_entry(&expected_ids[600].1), Some(EntryId(601)));
    }
}
