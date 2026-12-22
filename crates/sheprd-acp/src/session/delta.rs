//! Entry-level change tracking and client attach catch-up (`DeltaSnapshot` for
//! protocol revision 16+).

use std::collections::HashMap;

use sheprd_chat_protocol::{
    Change, Cursor, DeltaSnapshot, EntryId, ServerMessage, Transcript, VERSION,
};

use super::{
    Attach, CATCH_UP, Session, Subscriber, Update,
    media::{MediaBudget, change_has_image, tail_snapshot},
};

/// Tracks the last `seq` at which each live transcript entry was created or
/// modified, plus the newest truncation boundary in the current epoch.
#[derive(Default)]
pub(super) struct EntrySeqs {
    updated: HashMap<EntryId, u64>,
    truncated: Option<(EntryId, u64)>,
}

impl EntrySeqs {
    pub(super) fn record(&mut self, change: &Change, seq: u64) {
        match change {
            Change::Push { entry } | Change::Replace { entry } => {
                self.updated.insert(entry.id, seq);
            }
            Change::Append { id, .. } => {
                self.updated.insert(*id, seq);
            }
            Change::Truncate { before } => {
                self.updated.retain(|id, _| id >= before);
                self.truncated = Some((*before, seq));
            }
            _ => {}
        }
    }

    pub(super) fn clear(&mut self) {
        self.updated.clear();
        self.truncated = None;
    }

    /// Builds an entry-level [`DeltaSnapshot`] containing only entries created
    /// or modified strictly after `base_seq`, together with current metadata.
    pub(super) fn delta(
        &self,
        transcript: &Transcript,
        cursor: Cursor,
        base_seq: u64,
    ) -> DeltaSnapshot {
        let entries = transcript
            .entries
            .iter()
            .filter(|entry| self.updated.get(&entry.id).copied().unwrap_or(0) > base_seq)
            .cloned()
            .collect();
        let truncated_before = self
            .truncated
            .filter(|&(_, seq)| seq > base_seq)
            .map(|(before, _)| before);
        DeltaSnapshot {
            cursor,
            base_seq,
            truncated_before,
            entries,
            meta: transcript.meta(),
        }
    }
}

impl<R: FnMut(Update)> Session<R> {
    pub(super) fn attach(&mut self, attach: Attach) {
        let Attach {
            caps,
            conn,
            delta,
            local,
            outbox,
            since,
        } = attach;
        let welcome = ServerMessage::Welcome {
            agent: self.config.agent.clone(),
            pane: self.config.pane.clone(),
            version: VERSION,
        };
        if outbox.try_send(welcome).is_err() {
            return;
        }
        let mut floor = None;
        let sent = match since {
            Some(since) if since.epoch == self.epoch && since.seq <= self.seq => {
                let first = self.log.front().map_or(self.seq + 1, |(seq, _)| *seq);
                if since.seq + 1 >= first && self.seq - since.seq <= CATCH_UP {
                    let mut ok = true;
                    for (seq, change) in self.log.iter().filter(|(seq, _)| *seq > since.seq) {
                        let mut change = change.clone();
                        if caps.lazy_media && change_has_image(&change) {
                            self.media.strip_change(&mut change);
                        }
                        if outbox
                            .try_send(ServerMessage::Change {
                                change,
                                cursor: Cursor {
                                    epoch: self.epoch,
                                    seq: *seq,
                                },
                            })
                            .is_err()
                        {
                            ok = false;
                            break;
                        }
                    }
                    ok
                } else if delta {
                    let mut delta =
                        self.entry_seqs
                            .delta(&self.transcript, self.cursor(), since.seq);
                    if caps.lazy_media {
                        self.media.strip_entries(&mut delta.entries);
                    }
                    outbox
                        .try_send(ServerMessage::DeltaSnapshot(Box::new(delta)))
                        .is_ok()
                } else {
                    // On a same-epoch reconnect fallback to `Snapshot`, send the
                    // full in-memory transcript with `floor = None` so any live
                    // entries the client already paged in are refreshed and keep
                    // receiving live `Replace`/`Append` updates.
                    let mut snapshot = self.transcript.clone();
                    if caps.lazy_media {
                        self.media.strip_transcript(&mut snapshot);
                    }
                    outbox
                        .try_send(ServerMessage::Snapshot {
                            cursor: self.cursor(),
                            transcript: Box::new(snapshot),
                        })
                        .is_ok()
                }
            }
            _ => {
                let (mut snapshot, sliced_floor) =
                    tail_snapshot(&self.transcript, caps.initial_tail);
                floor = sliced_floor;
                if caps.lazy_media {
                    self.media.strip_transcript(&mut snapshot);
                }
                outbox
                    .try_send(ServerMessage::Snapshot {
                        cursor: self.cursor(),
                        transcript: Box::new(snapshot),
                    })
                    .is_ok()
            }
        };
        if !sent {
            return;
        }
        self.subscribers.push(Subscriber {
            caps,
            conn,
            floor,
            local,
            media_budget: MediaBudget::default(),
            virtual_pods: false,
            outbox,
        });
        if !local {
            self.emit(Change::Clients {
                count: self.remote_clients(),
            });
        }
    }

    /// Sends every client the whole transcript, after an edit that no change
    /// describes. The epoch stays, so clients keep the history they loaded,
    /// and the log goes, so none catches up past the edit without it.
    pub(super) fn resend_snapshot(&mut self) {
        self.seq += 1;
        self.log.clear();
        self.log_bytes = 0;
        let cursor = self.cursor();
        let full = ServerMessage::Snapshot {
            cursor,
            transcript: Box::new(self.transcript.clone()),
        };
        let stripped = self.subscribers.iter().any(|s| s.caps.lazy_media).then(|| {
            let mut transcript = self.transcript.clone();
            self.media.strip_transcript(&mut transcript);
            ServerMessage::Snapshot {
                cursor,
                transcript: Box::new(transcript),
            }
        });
        let before = self.remote_clients();
        self.subscribers.retain_mut(|subscriber| {
            // It now holds every live entry.
            subscriber.floor = None;
            let message = match &stripped {
                Some(stripped) if subscriber.caps.lazy_media => stripped,
                _ => &full,
            };
            subscriber.outbox.try_send(message.clone()).is_ok()
        });
        if self.remote_clients() != before {
            self.emit(Change::Clients {
                count: self.remote_clients(),
            });
        }
    }
}
