//! Synchronizing a [`ChatPane`]'s virtualized entry list, prepared text, and
//! folding state with its [`crate::chat::session::Session`].

use super::{ChatPane, diagnostics};
use crate::chat::{
    earlier, glide,
    list::{self, Splice},
};
use sheprd_chat_protocol::EntryId;
use std::time::Instant;

impl ChatPane {
    /// Takes an observed chat's status from its daemon. The list keys follow
    /// the status (an agent message still being written is prepared apart),
    /// so a change refreshes the view on its next shown poll.
    pub(crate) fn set_observed_status(&mut self, status: sheprd_chat_protocol::Status) -> bool {
        let changed = self.session.set_observed_status(status);
        self.view_stale |= changed;
        changed
    }

    /// Brings the list and the prepared bodies up to the transcript.
    pub(super) fn sync_view(&mut self) {
        let started = Instant::now();
        let keys = self.session.keys();
        let history = self.list_snapshots != self.session.snapshots();
        let prepended = if history {
            0
        } else {
            keys.first()
                .zip(self.list_keys.first())
                .filter(|(first, old_first)| first.0 < old_first.0)
                .and_then(|(_, old_first)| keys.iter().position(|(id, _)| *id == old_first.0))
                .unwrap_or(0)
        };
        if history {
            self.list_snapshots = self.session.snapshots();
            self.list_history = self.session.history_state();
            self.prepared.clear();
            self.selection.clear();
            self.text_geometry.clear();
            self.text_drag = Default::default();
            self.widgets.clear();
            self.restart_list(&keys);
        } else {
            let mut spliced_first = false;
            match list::splices(&self.list_keys, &keys) {
                Some(splices) => {
                    if self.list_keys.last() != keys.last() {
                        self.glide.note_output();
                    }
                    for Splice { range, count } in splices {
                        if range.start == 0 {
                            spliced_first = true;
                        }
                        if range.is_empty() && range.start == self.list.item_count() {
                            self.glide.note_added_rows(count);
                        }
                        glide::splice_in_place(&self.list, range, count);
                    }
                }
                None => {
                    spliced_first = true;
                    self.restart_list(&keys);
                }
            }
            let next_history = self.session.history_state();
            if self.list_history != next_history {
                self.list_history = next_history;
                if !spliced_first && !keys.is_empty() {
                    glide::splice_in_place(&self.list, 0..1, 1);
                }
            }
        }
        self.list_keys = keys;
        self.sync_tool_pane(history);
        // Entries the program dropped to keep its transcript bounded do not
        // come back, so neither does what was remembered of them.
        let entries = &self.session.transcript().entries;
        self.expanded
            .retain(|id| entries.binary_search_by_key(id, |entry| entry.id).is_ok());
        let text_started = Instant::now();
        self.refresh_text();
        let text_ms = crate::chat::millis_since(text_started);
        self.widgets.retain(&self.prepared);
        let prepared = &self.prepared;
        if prepended > 0 {
            self.effects
                .note_history(|entry| prepared.body(entry), &self.list_keys[..prepended]);
        }
        self.effects.sync(
            |entry| prepared.body(entry),
            &self.list_keys,
            history,
            crate::motion::now(),
        );
        diagnostics::view_synced(self, history, crate::chat::millis_since(started), text_ms);
    }

    /// Starts the list over for `keys`: at its end, unless the user left it
    /// above the end and the entry they were reading is still there, as it
    /// is when a reconnect sends the same transcript again.
    fn restart_list(&mut self, keys: &[(EntryId, u64)]) {
        let tail_changed = self.session.take_tail_changed();
        let top = self.list.logical_scroll_top();
        let place = self
            .glide
            .stopped()
            .then(|| self.list_keys.get(top.item_ix))
            .flatten()
            .and_then(|(reading, _)| keys.iter().position(|(id, _)| id == reading));
        self.list.reset(keys.len());
        match place {
            Some(item_ix) => {
                self.list.scroll_to(gpui::ListOffset { item_ix, ..top });
                if tail_changed
                    || self.list_keys.last().map(|key| key.0) != keys.last().map(|key| key.0)
                {
                    self.glide.note_output();
                }
            }
            None => self.glide.reset(&self.list),
        }
    }

    /// How many rows the list has, and the last one's version: what changes
    /// as entries come and grow.
    pub(crate) fn revision(&self) -> (usize, Option<(EntryId, u64)>) {
        (self.list_keys.len(), self.list_keys.last().copied())
    }

    /// Redraws one entry, such as a thought folding open.
    pub(crate) fn remeasure(&self, id: EntryId) {
        if let Some(index) = self.list_keys.iter().position(|(entry, _)| *entry == id) {
            glide::splice_in_place(&self.list, index..index + 1, 1);
        }
    }

    /// The fold over the turns a continued conversation brought, if any.
    pub(crate) fn earlier(&self) -> Option<earlier::Earlier> {
        earlier::earlier(self.session.transcript(), &self.expanded)
    }

    /// Opens the turns a continued conversation brought, or folds them
    /// again, then measures every row up to the header once more.
    pub(crate) fn toggle_earlier(&mut self, fold: earlier::Earlier) {
        self.toggle_expanded(fold.divider);
        let rows = fold.start + 1;
        glide::splice_in_place(&self.list, 0..rows, rows);
    }

    /// Shows each prompt with what was sent ahead of it, or stops, then
    /// measures every row again.
    pub(crate) fn toggle_as_sent(&mut self) {
        self.as_sent = !self.as_sent;
        let rows = self.list_keys.len();
        glide::splice_in_place(&self.list, 0..rows, rows);
    }

    /// Opens a folded card or folds an open one, then redraws it.
    pub(crate) fn toggle_expanded(&mut self, id: EntryId) {
        if !self.expanded.remove(&id) {
            self.expanded.insert(id);
        }
        self.refresh_text();
        self.remeasure(id);
    }

    /// Reprojects the selectable text after the transcript changes, or after
    /// folding a card changes what can be selected without changing it. Only
    /// entries whose visible content changed are reprojected.
    pub(crate) fn refresh_text(&mut self) {
        self.prepared.set_inspected_tool(self.tool_pane.inspected);
        self.prepared.set_expanded(&self.expanded);
        self.prepared
            .set_diagram_sources(self.code.diagram_sources());
        self.prepared
            .update(self.session.transcript(), &self.list_keys);
        self.selection.validate(self.prepared.text());
    }
}

impl super::Chats {
    /// Moves each visible list a frame's step toward its end while it follows a
    /// reply, or with `smooth` off all the way there, and says whether to
    /// draw another frame.
    pub(crate) fn glide(&mut self, now: Instant, smooth: bool) -> bool {
        let mut more = false;
        for pane in &mut self.panes {
            // Hidden lists get no layout to settle a scroll. They must not
            // schedule another window frame or consume a burst of new rows.
            if pane.stream_priority != sheprd_chat_protocol::mux::Priority::High
                || self.raw.contains(&pane.target)
            {
                continue;
            }
            if pane.selection.is_selecting() {
                more |= pane.tick_text_drag(now);
            } else if pane.selection.is_empty() {
                more |= pane.glide.tick(&pane.list, now, smooth);
            }
        }
        more
    }
}
