//! The `sheprd modal secret` cards open in Sheprd, which phones may answer
//! as they do a `:::secret` block. Sheprd offers the whole list again while
//! any is open, so one whose app is gone lapses.

use crate::control::vault::{Answered, CommandRequest, Offer};
use std::{
    collections::VecDeque,
    sync::{Mutex, MutexGuard, PoisonError},
    time::{Duration, Instant},
};
use tokio::sync::watch;

/// How long an offer stands when Sheprd does not renew it.
const LEASE: Duration = Duration::from_secs(15);
/// Receipts kept for Sheprd to read.
const MAX_ANSWERED: usize = 64;
/// Requests Sheprd took, kept closed to phones; more than it ever has open.
const MAX_TAKEN: usize = 64;

pub(crate) struct Commands {
    inner: Mutex<Inner>,
    /// The requests open now, for phones' live lists.
    open: watch::Sender<Vec<CommandRequest>>,
}

#[derive(Default)]
struct Inner {
    answered: VecDeque<Answered>,
    /// Requests being or already answered in Sheprd. An offer sent before
    /// the take may arrive after it, and must not open one again; Sheprd
    /// offers a card anew under a new id.
    taken: VecDeque<String>,
    offered_at: Option<Instant>,
}

impl Default for Commands {
    fn default() -> Self {
        Self {
            inner: Mutex::default(),
            open: watch::channel(Vec::new()).0,
        }
    }
}

impl Commands {
    pub(super) fn offer(&self, offer: Offer, now: Instant) -> Vec<Answered> {
        let Offer {
            mut requests,
            taking,
        } = offer;
        let mut inner = self.inner();
        inner.offered_at = Some(now);
        let answered: Vec<Answered> = inner
            .answered
            .iter()
            .filter(|one| {
                taking.as_ref() == Some(&one.id)
                    || requests.iter().any(|request| request.id == one.id)
            })
            .cloned()
            .collect();
        if let Some(taking) = taking
            && !answered.iter().any(|one| one.id == taking)
            && !inner.taken.contains(&taking)
        {
            if inner.taken.len() >= MAX_TAKEN {
                inner.taken.pop_front();
            }
            inner.taken.push_back(taking);
        }
        requests.retain(|request| {
            !inner.taken.contains(&request.id) && !answered.iter().any(|one| one.id == request.id)
        });
        self.set(requests);
        answered
    }

    /// The requests phones may answer at `now`.
    pub(crate) fn open(&self, now: Instant) -> Vec<CommandRequest> {
        let stands = self
            .inner()
            .offered_at
            .is_some_and(|at| now.saturating_duration_since(at) < LEASE);
        if stands {
            self.open.borrow().clone()
        } else {
            Vec::new()
        }
    }

    /// Closes the request `id`, whose receipt is `summary`, for Sheprd to
    /// hear of at its next offer.
    pub(super) fn answer(&self, id: &str, summary: &str) {
        let mut inner = self.inner();
        if inner.answered.len() >= MAX_ANSWERED {
            inner.answered.pop_front();
        }
        inner.answered.push_back(Answered {
            id: id.to_owned(),
            summary: summary.to_owned(),
        });
        let mut open = self.open.borrow().clone();
        open.retain(|request| request.id != id);
        self.set(open);
    }

    pub(crate) fn watch(&self) -> watch::Receiver<Vec<CommandRequest>> {
        self.open.subscribe()
    }

    fn set(&self, requests: Vec<CommandRequest>) {
        self.open.send_if_modified(|open| {
            let changed = *open != requests;
            *open = requests;
            changed
        });
    }

    fn inner(&self) -> MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests;
