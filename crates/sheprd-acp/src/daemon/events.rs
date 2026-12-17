//! Monotonic event sequence broadcaster with bounded replay history so Stream 0
//! clients never miss an event between `ListState` and live subscription.

use std::collections::VecDeque;

use crossbeam_channel::{Receiver, Sender, TrySendError, bounded};
use sheprd_daemon::protocol::{Event, EventKind};

/// Bounded event history retained in memory for `Hello { after_seq }` catch-up.
pub(crate) const MAX_EVENT_HISTORY: usize = 2_048;

/// Bounded per-subscriber queue depth so a stalled client never blocks the daemon.
const SUBSCRIBER_QUEUE: usize = 512;

/// Returned by [`EventBus::subscribe`] when `after_seq` cannot be replayed
/// contiguously from retained history (for example after a daemon restart or
/// ring eviction), requiring the client to resync with `ListState`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct CursorExpired;

struct Subscriber {
    id: u64,
    tx: Sender<Event>,
}

/// Monotonically sequenced event broadcaster.
pub(crate) struct EventBus {
    seq: u64,
    next_sub_id: u64,
    history: VecDeque<Event>,
    subscribers: Vec<Subscriber>,
}

impl EventBus {
    pub(crate) fn new(initial_seq: u64) -> Self {
        Self {
            seq: initial_seq,
            next_sub_id: 1,
            history: VecDeque::new(),
            subscribers: Vec::new(),
        }
    }

    pub(crate) fn current_seq(&self) -> u64 {
        self.seq
    }

    /// Assigns the next sequence number, records `kind` in the bounded ring,
    /// and fans out to every connected subscriber without blocking.
    pub(crate) fn publish(&mut self, kind: EventKind) -> Event {
        self.seq = self.seq.saturating_add(1);
        let event = Event {
            seq: self.seq,
            kind,
        };
        if self.history.len() >= MAX_EVENT_HISTORY {
            self.history.pop_front();
        }
        self.history.push_back(event.clone());
        self.subscribers
            .retain(|sub| match sub.tx.try_send(event.clone()) {
                Ok(()) => true,
                Err(TrySendError::Disconnected(_) | TrySendError::Full(_)) => false,
            });
        event
    }

    /// Registers a new subscriber, replaying any retained events strictly after
    /// `after_seq` before returning `(subscriber_id, current_seq, receiver)`.
    ///
    /// Returns [`Err(CursorExpired)`] if `after_seq` is outside the contiguous
    /// range retained in memory (either ahead of `self.seq` or older than the
    /// oldest retained event, including after a daemon restart).
    pub(crate) fn subscribe(
        &mut self,
        after_seq: Option<u64>,
    ) -> Result<(u64, u64, Receiver<Event>), CursorExpired> {
        if let Some(cursor) = after_seq {
            let contiguous = cursor == self.seq
                || (cursor < self.seq
                    && self
                        .history
                        .front()
                        .is_some_and(|first| first.seq <= cursor.saturating_add(1)));
            if !contiguous {
                return Err(CursorExpired);
            }
        }
        let id = self.next_sub_id;
        self.next_sub_id = self.next_sub_id.saturating_add(1);
        let backlog = after_seq
            .map(|cursor| self.history.iter().filter(|e| e.seq > cursor).count())
            .unwrap_or(0);
        let capacity = SUBSCRIBER_QUEUE.max(backlog.saturating_add(64));
        let (tx, rx) = bounded(capacity);
        if let Some(cursor) = after_seq {
            for event in self.history.iter().filter(|event| event.seq > cursor) {
                let _ = tx.try_send(event.clone());
            }
        }
        self.subscribers.push(Subscriber { id, tx });
        Ok((id, self.seq, rx))
    }

    pub(crate) fn unsubscribe(&mut self, id: u64) {
        self.subscribers.retain(|sub| sub.id != id);
    }
}
