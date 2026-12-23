//! What the person typed in a chat's composer and has not sent, kept across
//! a restart of the app as the phone keeps its own, and marked with a pencil
//! on the agent's row so a draft is not forgotten. A draft belongs to the
//! chat it was typed in: it comes back only into the same program's
//! composer, and a different chat later shown in that pane drops it. Drafts
//! stay on this computer; every window shares them.

use crate::{SheprdWindow, state_file};
use gpui::{App, Context, Global, Subscription};
use serde::{Deserialize, Serialize};
use std::{collections::BTreeSet, path::PathBuf, sync::Arc};

/// Drafts kept; the least recently edited go first beyond this.
pub(super) const MAX_DRAFTS: usize = 64;
/// Bytes of one draft's text; a longer one keeps its beginning.
const MAX_TEXT_BYTES: usize = 32 * 1024;
/// Bytes of a host, pane, or chat id. A longer one keeps no draft.
const MAX_FIELD_BYTES: usize = 1024;
/// Bytes of a display label saved with a draft.
const MAX_META_BYTES: usize = 256;
/// Room for the most drafts kept, each as large as accepted: JSON escapes a
/// control character in six bytes, plus field names and punctuation.
const MAX_FILE_BYTES: u64 =
    (MAX_DRAFTS * (6 * (MAX_TEXT_BYTES + 5 * MAX_FIELD_BYTES) + 256) + 64) as u64;
const FILE: &str = "chat-drafts.json";
/// How long typing must pause before the drafts are written.
const SAVE_DELAY: std::time::Duration = std::time::Duration::from_millis(500);

pub(crate) mod navigate;
pub(crate) mod shared;

/// The pane a draft was typed in, named so the sidebar can find its row for
/// any listed host, not only the one the window shows.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub(crate) enum Place {
    /// A Herdr 1 pane, on the host the app lists by `endpoint`.
    Herdr { endpoint: String, pane: String },
    /// A herdr-core terminal, by the host-scoped key the window gives its
    /// chat (`core_pane::key_on`).
    Core { key: String },
}

impl Place {
    fn valid(&self) -> bool {
        let fields: &[&str] = match self {
            Self::Herdr { endpoint, pane } => &[endpoint, pane],
            Self::Core { key } => &[key],
        };
        fields
            .iter()
            .all(|field| !field.is_empty() && field.len() <= MAX_FIELD_BYTES)
    }
}

/// The places holding a draft, which the sidebar marks.
pub(crate) type Marks = BTreeSet<Place>;

/// Optional display context captured when a draft is saved, used as a fallback
/// when the chat's host is offline or its pane has been closed.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct DraftMeta {
    pub(crate) agent: Option<String>,
    pub(crate) workspace: Option<String>,
    pub(crate) updated_ms: Option<u64>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Draft {
    pub(crate) place: Place,
    /// The chat's endpoint id, so another chat in the pane does not get it.
    pub(crate) chat: String,
    pub(crate) text: String,
    /// Which edit this is, so a composer that never saw it cannot clear it.
    #[serde(default)]
    pub(crate) version: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) agent: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) workspace: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) updated_ms: Option<u64>,
}

impl Draft {
    fn valid(&self) -> bool {
        self.place.valid()
            && !self.chat.is_empty()
            && self.chat.len() <= MAX_FIELD_BYTES
            && self.text.len() <= MAX_TEXT_BYTES
            && !self.text.trim().is_empty()
            && self
                .agent
                .as_deref()
                .is_none_or(|agent| agent.len() <= MAX_FIELD_BYTES)
            && self
                .workspace
                .as_deref()
                .is_none_or(|workspace| workspace.len() <= MAX_FIELD_BYTES)
    }
}

#[derive(Serialize, Deserialize)]
struct Saved {
    drafts: Vec<Draft>,
}

fn parse(bytes: &[u8]) -> crate::Result<Vec<Draft>> {
    let saved: Saved = serde_json::from_slice(bytes)?;
    let mut drafts: Vec<Draft> = saved.drafts.into_iter().filter(Draft::valid).collect();
    // One draft per place, the latest edit winning, within the bound.
    let mut seen = BTreeSet::new();
    drafts.reverse();
    drafts.retain(|draft| seen.insert(draft.place.clone()));
    drafts.truncate(MAX_DRAFTS);
    drafts.reverse();
    Ok(drafts)
}

/// `text` within `limit`, cut at a character boundary.
fn bounded_to(text: &str, limit: usize) -> &str {
    if text.len() <= limit {
        return text;
    }
    let mut end = limit;
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    &text[..end]
}

/// `text` within [`MAX_TEXT_BYTES`], cut at a character boundary.
fn bounded(text: &str) -> &str {
    bounded_to(text, MAX_TEXT_BYTES)
}

fn bounded_meta(text: Option<&str>) -> Option<String> {
    let text = text?.trim();
    (!text.is_empty()).then(|| bounded_to(text, MAX_META_BYTES).to_owned())
}

/// What a composer holds of the stored draft at its place: the version it
/// restored or last wrote, which only it may clear.
pub(crate) type Seen = Option<u64>;

/// Where a composer's draft stands on disk.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Kept {
    /// Typed since the last write.
    #[default]
    Saving,
    Saved,
    /// Saved only up to [`MAX_TEXT_BYTES`].
    Partly,
    /// The drafts cannot be written here, or writing them failed.
    Not,
}

/// The app's drafts, oldest edit first.
#[derive(Default)]
pub(crate) struct Drafts {
    drafts: Vec<Draft>,
    marks: Arc<Marks>,
    /// The last version given out.
    version: u64,
    /// Edits not yet handed to the writer.
    dirty: bool,
    /// Whether a save is already waiting out [`SAVE_DELAY`].
    save_pending: bool,
    writer: Option<state_file::Writer<Saved>>,
    quitting: bool,
}

impl Global for Drafts {}

impl Drafts {
    fn path() -> Option<PathBuf> {
        crate::preferences::state_dir().map(|dir| dir.join(FILE))
    }

    /// Called before starting GPUI. A missing or damaged file keeps nothing.
    pub(crate) fn load() -> Self {
        Self::at(Self::path())
    }

    fn at(path: Option<PathBuf>) -> Self {
        let drafts: Vec<Draft> = path
            .as_deref()
            .map(|path| {
                state_file::read(path, MAX_FILE_BYTES)
                    .and_then(|bytes| bytes.as_deref().map_or(Ok(Vec::new()), parse))
            })
            .transpose()
            .unwrap_or_else(|error| {
                tracing::warn!(%error, "Cannot restore the chat drafts");
                None
            })
            .unwrap_or_default();
        let writer = path.and_then(|path| {
            state_file::Writer::start("chat-drafts", path)
                .inspect_err(|error| tracing::warn!(%error, "Cannot start the chat drafts worker"))
                .ok()
        });
        let marks = Arc::new(drafts.iter().map(|draft| draft.place.clone()).collect());
        let version = drafts.iter().map(|draft| draft.version).max().unwrap_or(0);
        Self {
            drafts,
            marks,
            version,
            writer,
            ..Self::default()
        }
    }

    pub(crate) fn install(self, cx: &mut App) {
        cx.set_global(self);
        cx.on_app_quit(|cx| {
            let drafts = cx.global_mut::<Self>();
            // What was typed within the last moment is saved too.
            drafts.flush();
            drafts.quitting = true;
            let writer = drafts.writer.take();
            cx.background_executor().spawn(async move {
                if let Some(writer) = writer {
                    writer.finish();
                }
            })
        })
        .detach();
    }

    fn at_place(&self, place: &Place) -> Option<&Draft> {
        self.drafts.iter().find(|draft| draft.place == *place)
    }

    /// The draft typed in `chat` at `place`, with its version.
    fn text(&self, place: &Place, chat: &str) -> Option<(&str, u64)> {
        self.at_place(place)
            .filter(|draft| draft.chat == chat)
            .map(|draft| (draft.text.as_str(), draft.version))
    }

    /// What [`Self::set`] would leave the composer holding, when it would
    /// change nothing.
    fn unchanged(&self, place: &Place, chat: &str, text: &str, seen: Seen) -> Option<Seen> {
        let text = bounded(text);
        match self.at_place(place) {
            Some(draft) if draft.chat == chat && draft.text == text => Some(Some(draft.version)),
            // Only a composer that saw the stored draft may clear it: another
            // window's newer text stays when this one sends older text.
            Some(draft) if draft.chat == chat && text.trim().is_empty() => {
                (seen != Some(draft.version)).then_some(None)
            }
            Some(_) => None,
            None => text.trim().is_empty().then_some(None),
        }
    }

    /// Keeps `text` as the draft of `chat` at `place`, replacing whatever
    /// that place held; blank text removes it, if `seen` is the version
    /// stored. Returns the version the composer now holds.
    #[cfg(test)]
    fn set(&mut self, place: &Place, chat: &str, text: &str, seen: Seen) -> Seen {
        self.set_with_meta(place, chat, text, seen, DraftMeta::default())
    }

    fn set_with_meta(
        &mut self,
        place: &Place,
        chat: &str,
        text: &str,
        seen: Seen,
        meta: DraftMeta,
    ) -> Seen {
        if !place.valid() || chat.is_empty() || chat.len() > MAX_FIELD_BYTES {
            return None;
        }
        if let Some(held) = self.unchanged(place, chat, text, seen) {
            return held;
        }
        let previous = self
            .drafts
            .iter()
            .find(|draft| draft.place == *place && draft.chat == chat)
            .cloned();
        self.drafts.retain(|draft| draft.place != *place);
        let text = bounded(text);
        let held = if text.trim().is_empty() {
            None
        } else {
            self.version += 1;
            let agent = bounded_meta(meta.agent.as_deref())
                .or_else(|| previous.as_ref().and_then(|draft| draft.agent.clone()));
            let workspace = bounded_meta(meta.workspace.as_deref())
                .or_else(|| previous.as_ref().and_then(|draft| draft.workspace.clone()));
            let updated_ms = meta
                .updated_ms
                .or_else(|| previous.as_ref().and_then(|draft| draft.updated_ms));
            self.drafts.push(Draft {
                place: place.clone(),
                chat: chat.to_owned(),
                text: text.to_owned(),
                version: self.version,
                agent,
                workspace,
                updated_ms,
            });
            if self.drafts.len() > MAX_DRAFTS {
                let excess = self.drafts.len() - MAX_DRAFTS;
                self.drafts.drain(..excess);
            }
            Some(self.version)
        };
        self.refresh_marks();
        self.dirty = true;
        held
    }

    /// Removes the draft at `place`, returning whether one existed.
    fn remove_place(&mut self, place: &Place) -> bool {
        let before = self.drafts.len();
        self.drafts.retain(|draft| draft.place != *place);
        if self.drafts.len() == before {
            return false;
        }
        self.refresh_marks();
        self.dirty = true;
        true
    }

    fn refresh_marks(&mut self) {
        // A new set only when a pencil comes or goes, not with each key.
        let marks: Marks = self
            .drafts
            .iter()
            .map(|draft| draft.place.clone())
            .collect();
        if marks != *self.marks {
            self.marks = Arc::new(marks);
        }
    }

    /// Hands the drafts to the writer, if anything changed since.
    fn flush(&mut self) {
        if !std::mem::take(&mut self.dirty) || self.quitting {
            return;
        }
        if let Some(writer) = &self.writer {
            writer.save(Saved {
                drafts: self.drafts.clone(),
            });
        }
    }

    /// Saves a moment after typing stops rather than with each key, so the
    /// drafts are copied and written once a pause, not once a keystroke.
    fn save_soon(cx: &mut App) {
        let drafts = cx.global_mut::<Self>();
        if drafts.save_pending || drafts.writer.is_none() {
            return;
        }
        drafts.save_pending = true;
        cx.spawn(async move |cx: &mut gpui::AsyncApp| {
            cx.background_executor().timer(SAVE_DELAY).await;
            cx.update(|cx| {
                let drafts = cx.global_mut::<Self>();
                drafts.save_pending = false;
                drafts.flush();
            });
        })
        .detach();
    }

    /// Where the draft `text` stands on disk: still being written, kept,
    /// kept only in part for its length, or not kept at all.
    pub(crate) fn kept(cx: &App, text: &str) -> Kept {
        let Some(drafts) = cx.try_global::<Self>() else {
            return Kept::Not;
        };
        let Some(writer) = &drafts.writer else {
            return Kept::Not;
        };
        if drafts.save_pending || drafts.dirty {
            return Kept::Saving;
        }
        match writer.written() {
            state_file::Written::Pending => Kept::Saving,
            state_file::Written::Failed => Kept::Not,
            state_file::Written::Saved if text.len() > MAX_TEXT_BYTES => Kept::Partly,
            state_file::Written::Saved => Kept::Saved,
        }
    }

    /// The places holding a draft, shared until one comes or goes.
    pub(crate) fn current(cx: &App) -> Arc<Marks> {
        cx.try_global::<Self>()
            .map(|drafts| drafts.marks.clone())
            .unwrap_or_default()
    }

    /// All kept drafts, most recently edited first.
    pub(crate) fn list(cx: &App) -> Vec<Draft> {
        cx.try_global::<Self>()
            .map(|drafts| drafts.drafts.iter().rev().cloned().collect())
            .unwrap_or_default()
    }

    /// Atomically moves `source` into `dest_place` with `text` when `text` can
    /// be persisted in full, freeing `source`'s slot before saving so recovery
    /// at [`MAX_DRAFTS`] never evicts an unrelated draft. If `text` would be
    /// truncated or `dest_place`/`chat` is invalid, `source` is kept intact.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn recover_into(
        cx: &mut App,
        source: &Place,
        dest_place: &Place,
        dest_chat: &str,
        text: &str,
        seen: Seen,
        meta: DraftMeta,
    ) -> Seen {
        let can_persist_full = text.len() <= MAX_TEXT_BYTES
            && !text.trim().is_empty()
            && dest_place.valid()
            && !dest_chat.is_empty()
            && dest_chat.len() <= MAX_FIELD_BYTES;
        if !can_persist_full {
            return Self::record_with_meta(cx, dest_place, dest_chat, text, seen, meta);
        }
        if !cx.has_global::<Self>() {
            cx.set_global(Self::default());
        }
        let held = cx
            .global_mut::<Self>()
            .move_draft(source, dest_place, dest_chat, text, seen, meta);
        Self::save_soon(cx);
        held
    }

    fn move_draft(
        &mut self,
        source: &Place,
        dest_place: &Place,
        dest_chat: &str,
        text: &str,
        seen: Seen,
        meta: DraftMeta,
    ) -> Seen {
        let removed_source = if source != dest_place {
            let before = self.drafts.len();
            self.drafts.retain(|draft| draft.place != *source);
            self.drafts.len() != before
        } else {
            false
        };
        let held = self.set_with_meta(dest_place, dest_chat, text, seen, meta);
        if removed_source {
            self.refresh_marks();
            self.dirty = true;
        }
        held
    }

    /// Removes the draft at `place`, scheduling a write if one was removed.
    pub(crate) fn remove(cx: &mut App, place: &Place) -> bool {
        if !cx.has_global::<Self>() {
            return false;
        }
        let removed = cx.global_mut::<Self>().remove_place(place);
        if removed {
            Self::save_soon(cx);
        }
        removed
    }

    /// The draft to show in a new composer for `chat` at `place`, with its
    /// version. A draft another chat left in that place is dropped, so its
    /// pencil goes.
    fn restore(cx: &mut App, place: &Place, chat: &str) -> Option<(String, u64)> {
        let drafts = cx.try_global::<Self>()?;
        if let Some((text, version)) = drafts.text(place, chat) {
            return Some((text.to_owned(), version));
        }
        Self::record(cx, place, chat, "", None);
        None
    }

    /// [`Self::set`], touching the global only when something changes, so
    /// windows are not told of every key that leaves the draft as it was.
    /// Creates an unsaved store for fixtures that never installed one.
    pub(super) fn record(cx: &mut App, place: &Place, chat: &str, text: &str, seen: Seen) -> Seen {
        Self::record_with_meta(cx, place, chat, text, seen, DraftMeta::default())
    }

    pub(super) fn record_with_meta(
        cx: &mut App,
        place: &Place,
        chat: &str,
        text: &str,
        seen: Seen,
        meta: DraftMeta,
    ) -> Seen {
        if let Some(held) = cx
            .try_global::<Self>()
            .and_then(|drafts| drafts.unchanged(place, chat, text, seen))
        {
            return held;
        }
        if !cx.has_global::<Self>() {
            cx.set_global(Self::default());
        }
        let held = cx
            .global_mut::<Self>()
            .set_with_meta(place, chat, text, seen, meta);
        Self::save_soon(cx);
        held
    }

    #[cfg(test)]
    fn finish(&mut self) {
        self.flush();
        if let Some(writer) = self.writer.take() {
            writer.finish();
        }
    }
}

impl SheprdWindow {
    /// Follows the drafts every window keeps, redrawing the sidebar only
    /// when a pencil comes or goes, or while a chat's drafts popover is open.
    pub(crate) fn observe_chat_drafts(cx: &mut Context<Self>) -> Subscription {
        cx.observe_global::<Drafts>(|this, cx| {
            let marks = Drafts::current(cx);
            let marks_changed = !Arc::ptr_eq(&marks, &this.chat_drafts);
            let mut popover_open = false;
            for pane in this.chats.panes_mut() {
                if pane.menu == Some(super::chats::Menu::Drafts) {
                    pane.drafts_menu.note_drafts(marks.len());
                    popover_open = true;
                }
            }
            if marks_changed {
                this.chat_drafts = marks;
            }
            if marks_changed || popover_open {
                cx.notify();
            }
        })
    }

    /// Where the chat for `target` keeps its draft: its Herdr 1 pane on the
    /// host this window shows, or its herdr-core terminal.
    pub(super) fn chat_draft_place(&self, target: &super::Target) -> Option<Place> {
        match target.surface {
            super::Surface::Herdr => Some(Place::Herdr {
                endpoint: self.endpoints.get(self.selected_endpoint)?.id.clone(),
                pane: target.pane_id.clone(),
            }),
            super::Surface::Core(_) | super::Surface::RemoteCore { .. } => Some(Place::Core {
                key: target.pane_id.clone(),
            }),
        }
    }

    /// The draft a new composer for the chat in `pane_id` starts with, and
    /// its version.
    pub(super) fn restored_chat_draft(&self, pane_id: &str, cx: &mut App) -> Option<(String, u64)> {
        let target = &self.chats.pane(pane_id)?.target;
        let place = self.chat_draft_place(target)?;
        Drafts::restore(cx, &place, target.endpoint.as_str())
    }

    /// Keeps what the composer of the chat in `pane_id` now holds.
    pub(super) fn save_chat_draft(&mut self, pane_id: &str, cx: &mut App) {
        let Some(pane) = self.chats.pane(pane_id) else {
            return;
        };
        let Some(composer) = &pane.composer else {
            return;
        };
        let Some(place) = self.chat_draft_place(&pane.target) else {
            return;
        };
        // A code or key the sign-in asked for is never kept on disk; the
        // message set aside for it is.
        let text = if super::view::sign_in::wants_code(pane) {
            pane.sign_in.held().to_owned()
        } else {
            composer.read(cx).text().to_owned()
        };
        let chat = pane.target.endpoint.as_str().to_owned();
        let meta = DraftMeta {
            agent: Some(pane.session.agent().to_owned()),
            workspace: self.draft_workspace_label(&place, cx),
            updated_ms: Some(super::now_ms()),
        };
        let seen = Drafts::record_with_meta(cx, &place, &chat, &text, pane.draft_seen, meta);
        if let Some(pane) = self.chats.pane_mut(pane_id) {
            pane.draft_seen = seen;
        }
    }
}

#[cfg(test)]
mod tests;
