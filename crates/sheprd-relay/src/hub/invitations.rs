//! What shared sessions publish through their listeners: sealed invitations
//! the relay cannot open, and link-preview cards that are public by design.
//! The relay files each under the id the host chose and hands it to whoever
//! asks for that id. Each goes with its listener, each kind stays within its
//! own budget, and a large message is only read within a budget all
//! listeners share.

use super::{Hub, State};
use crate::{
    RouteId,
    wire::{InvitationId, MAX_CARD, MAX_INVITATION, MAX_MESSAGE},
};
#[cfg(feature = "quic-server")]
use std::sync::atomic::{AtomicUsize, Ordering};
use std::{
    collections::HashMap,
    sync::Arc,
    time::{Duration, Instant},
};

/// Invitations one listener may hold: a share's links.
pub const MAX_PER_LISTENER: usize = 16;
/// Sealed bytes the relay holds in all.
pub const MAX_BYTES: usize = 4096 * MAX_INVITATION;
/// Cards one listener may hold, one per link.
pub const MAX_CARDS_PER_LISTENER: usize = 16;
/// Card bytes the relay holds in all.
pub const MAX_CARD_BYTES: usize = 64 * 1024 * 1024;
/// Bytes of large listener messages being read at once, across listeners:
/// what a public relay's listeners can make it buffer, however many.
pub const MAX_LARGE_READING: usize = 16 * 1024 * 1024;
const _: () = assert!(MAX_LARGE_READING >= MAX_MESSAGE && MAX_CARD_BYTES >= MAX_CARD);

/// Which store a published item goes in.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Kind {
    Invitation,
    Card,
}

impl Kind {
    const fn limits(self) -> (usize, usize) {
        match self {
            Self::Invitation => (MAX_PER_LISTENER, MAX_BYTES),
            Self::Card => (MAX_CARDS_PER_LISTENER, MAX_CARD_BYTES),
        }
    }
}

#[derive(Debug, Default)]
pub(super) struct Invitations {
    bytes: usize,
    held: HashMap<InvitationId, Held>,
}

#[derive(Debug)]
struct Held {
    source: std::net::IpAddr,
    expires: Instant,
    generation: u64,
    route: RouteId,
    bytes: Arc<[u8]>,
}

impl Invitations {
    /// Lets go of `route`'s items, as its listener stops.
    pub(super) fn remove_route(&mut self, route: &RouteId) {
        self.retain(|held| held.route != *route);
    }

    pub(super) fn has(&self, id: &InvitationId, now: Instant) -> bool {
        self.held.get(id).is_some_and(|held| held.expires > now)
    }

    fn retain(&mut self, mut keep: impl FnMut(&Held) -> bool) {
        let mut freed = 0;
        self.held.retain(|_, held| {
            let kept = keep(held);
            if !kept {
                freed += held.bytes.len();
            }
            kept
        });
        self.bytes -= freed;
    }
}

impl State {
    fn store(&mut self, kind: Kind) -> &mut Invitations {
        match kind {
            Kind::Invitation => &mut self.invitations,
            Kind::Card => &mut self.cards,
        }
    }
}

impl Hub {
    /// Holds `bytes` under `id` for `route`'s listener `generation`, for
    /// `lifetime`. False when that listener is gone, the id is another's,
    /// or a budget is spent. The same listener may hold its own id again.
    pub(super) fn publish(
        &self,
        kind: Kind,
        (route, generation): (RouteId, u64),
        id: InvitationId,
        bytes: Vec<u8>,
        lifetime: Duration,
    ) -> bool {
        let mut state = self.state();
        let Some(listener) = state
            .listeners
            .get(&route)
            .filter(|l| l.generation == generation)
        else {
            return false;
        };
        let source = crate::bucket::source_key(listener.address);
        let (per_listener, budget) = kind.limits();
        let now = Instant::now();
        if kind == Kind::Card && state.snapshots.has_card(&id, now) {
            return false;
        }
        let store = state.store(kind);
        store.retain(|held| held.expires > now);
        let mine = |held: &Held| held.route == route && held.generation == generation;
        let used: usize = store
            .held
            .iter()
            .filter(|(key, item)| **key != id && item.source == source)
            .map(|(_, item)| item.bytes.len())
            .sum();
        if used + bytes.len() > budget / 16 {
            return false;
        }
        match store.held.get(&id) {
            Some(held) if mine(held) => {
                store.bytes -= held.bytes.len();
                store.held.remove(&id);
            }
            Some(_) => return false,
            None => {}
        }
        let count = store.held.values().filter(|held| mine(held)).count();
        if count >= per_listener || store.bytes + bytes.len() > budget {
            return false;
        }
        store.bytes += bytes.len();
        store.held.insert(
            id,
            Held {
                source,
                expires: now + lifetime,
                generation,
                route,
                bytes: bytes.into(),
            },
        );
        true
    }

    fn published(&self, kind: Kind, id: &InvitationId) -> Option<Arc<[u8]>> {
        let mut state = self.state();
        let held = state.store(kind).held.get(id)?;
        let (route, generation, expires) = (held.route, held.generation, held.expires);
        let bytes = Arc::clone(&held.bytes);
        let listening = state
            .listeners
            .get(&route)
            .is_some_and(|listener| listener.generation == generation);
        (listening && expires > Instant::now()).then_some(bytes)
    }

    /// The sealed bytes held under `id`, while their listener listens and
    /// they have not expired.
    #[must_use]
    pub fn invitation(&self, id: &InvitationId) -> Option<Arc<[u8]>> {
        self.published(Kind::Invitation, id)
    }

    /// The card held under `id`, from either a live listener or an unexpired
    /// static snapshot.
    #[must_use]
    pub fn card(&self, id: &InvitationId) -> Option<Arc<[u8]>> {
        self.published(Kind::Card, id)
            .or_else(|| self.state().snapshots.card(id, Instant::now()))
    }

    /// The budget large listener messages are read within.
    #[cfg(feature = "quic-server")]
    pub(crate) fn large_messages(&self) -> Arc<Reading> {
        Arc::clone(&self.reading)
    }
}

/// Bytes of large listener messages being read, against
/// [`MAX_LARGE_READING`].
#[cfg(feature = "quic-server")]
#[derive(Debug, Default)]
pub struct Reading(AtomicUsize);

#[cfg(feature = "quic-server")]
impl Reading {
    /// Reserves `bytes`, or says the budget is spent.
    pub(crate) fn hold(&self, bytes: usize) -> bool {
        self.0
            .try_update(Ordering::AcqRel, Ordering::Acquire, |used| {
                used.checked_add(bytes)
                    .filter(|total| *total <= MAX_LARGE_READING)
            })
            .is_ok()
    }

    pub(crate) fn release(&self, bytes: usize) {
        self.0.fetch_sub(bytes, Ordering::AcqRel);
    }
}
