//! Bounded in-memory store for encrypted static session snapshots and their
//! optional link-preview cards. Unlike live invitations, snapshots survive
//! after the publishing computer disconnects, until their expiry passes, the
//! owner deletes them early, or the relay restarts. Nothing reaches disk, and
//! the relay never sees plaintext or link secrets.

use super::{Hub, tally::Counts};
use crate::{
    bucket::source_key,
    guard::wide_key,
    wire::{DeleteToken, InvitationId, MAX_CARD, MAX_STATIC_SHARE, static_delete_hash},
};
use std::{
    collections::{HashMap, HashSet},
    net::IpAddr,
    sync::Arc,
    time::{Duration, Instant},
};

/// Active static snapshots one IP (IPv4 /32 or IPv6 /64) may hold on a public
/// relay.
pub const MAX_PER_IP_PUBLIC: usize = 4;
/// Bytes of static snapshots + cards one IP may hold on a public relay.
pub const MAX_BYTES_PER_IP_PUBLIC: usize = 4 * 1024 * 1024;
/// Active static snapshots one wide block (/24 or /48) may hold on a public
/// relay.
pub const MAX_PER_BLOCK_PUBLIC: usize = 16;
/// Bytes of static snapshots + cards one wide block may hold on a public relay.
pub const MAX_BYTES_PER_BLOCK_PUBLIC: usize = 16 * 1024 * 1024;

/// Active static snapshots one IP may hold on a private relay (listen token
/// required).
pub const MAX_PER_IP_PRIVATE: usize = 32;
/// Bytes of static snapshots + cards one IP may hold on a private relay.
pub const MAX_BYTES_PER_IP_PRIVATE: usize = 32 * 1024 * 1024;
/// Active static snapshots one wide block may hold on a private relay.
pub const MAX_PER_BLOCK_PRIVATE: usize = 64;

/// Static publish requests allowed per minute per address.
pub const PUBLISHES_PER_MINUTE_PUBLIC: u32 = 12;
pub const PUBLISHES_PER_MINUTE_PRIVATE: u32 = 60;

/// Result of attempting to delete a static snapshot by its delete token.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum DeleteOutcome {
    Deleted,
    NotFound,
    Denied,
}

#[derive(Clone, Copy, Debug)]
struct Quota {
    total_bytes: usize,
    per_ip: usize,
    bytes_per_ip: usize,
    per_block: usize,
    bytes_per_block: usize,
}

impl Quota {
    fn for_hub(hub: &Hub) -> Self {
        let total_bytes = hub.limits.max_static_share_bytes;
        if hub.access.requires_token() {
            Self {
                total_bytes,
                per_ip: MAX_PER_IP_PRIVATE,
                bytes_per_ip: MAX_BYTES_PER_IP_PRIVATE.min(total_bytes),
                per_block: MAX_PER_BLOCK_PRIVATE,
                bytes_per_block: total_bytes,
            }
        } else {
            Self {
                total_bytes,
                per_ip: MAX_PER_IP_PUBLIC,
                bytes_per_ip: MAX_BYTES_PER_IP_PUBLIC.min(total_bytes),
                per_block: MAX_PER_BLOCK_PUBLIC,
                bytes_per_block: MAX_BYTES_PER_BLOCK_PUBLIC.min(total_bytes),
            }
        }
    }
}

#[derive(Debug, Default)]
pub(super) struct Snapshots {
    bytes: usize,
    held: HashMap<InvitationId, Held>,
    /// Maps a static card's public id back to its owning snapshot id so cards
    /// expire and delete atomically with their snapshot.
    cards: HashMap<InvitationId, InvitationId>,
    /// Snapshot and card ids currently reserved by in-flight uploads whose
    /// declared bytes are already charged against global, per-IP, and block
    /// quotas.
    reserved_ids: HashSet<InvitationId>,
    reserved_cards: HashSet<InvitationId>,
    uploads: Counts<IpAddr>,
    counts_ip: Counts<IpAddr>,
    counts_block: Counts<IpAddr>,
    bytes_ip: Counts<IpAddr>,
    bytes_block: Counts<IpAddr>,
}

/// An in-flight static snapshot upload reservation charged against this relay's
/// global, per-IP, and wide-block snapshot quotas before reading the body.
/// Dropping it without calling [`Self::commit`] releases the reservation.
pub struct StaticReservation {
    hub: Arc<Hub>,
    address: IpAddr,
    id: InvitationId,
    card_id: Option<InvitationId>,
    total_bytes: usize,
    committed: bool,
}

impl StaticReservation {
    /// Atomically converts this reservation into a stored static snapshot (and
    /// optional card). Returns `false` if validation fails, in which case
    /// dropping the reservation releases the quota.
    #[must_use]
    pub fn commit(
        mut self,
        bytes: Vec<u8>,
        card: Option<(InvitationId, Vec<u8>)>,
        delete_hash: [u8; 32],
        lifetime: Duration,
    ) -> bool {
        let max = self.hub.limits.max_static_share_duration;
        if max.is_zero() || lifetime.is_zero() || lifetime > max {
            return false;
        }
        if bytes.is_empty() || bytes.len() > MAX_STATIC_SHARE {
            return false;
        }
        if let Some((cid, ref png)) = card
            && (Some(cid) != self.card_id || png.is_empty() || png.len() > MAX_CARD)
        {
            return false;
        }
        if card.is_none() && self.card_id.is_some() {
            return false;
        }
        let actual_total = bytes.len() + card.as_ref().map_or(0, |(_, png)| png.len());
        if actual_total != self.total_bytes {
            return false;
        }
        let now = Instant::now();
        let mut state = self.hub.state();
        state.snapshots.prune(now);
        if self.card_id.is_some_and(|cid| state.cards.has(&cid, now)) {
            return false;
        }
        state.snapshots.commit_reserved(
            self.address,
            self.id,
            bytes,
            card,
            delete_hash,
            now + lifetime,
        );
        self.committed = true;
        true
    }
}

impl Drop for StaticReservation {
    fn drop(&mut self) {
        if !self.committed {
            self.hub.state().snapshots.release_reservation(
                self.address,
                &self.id,
                self.card_id.as_ref(),
                self.total_bytes,
            );
        }
    }
}

#[derive(Debug)]
struct Held {
    expires: Instant,
    address: IpAddr,
    delete_hash: [u8; 32],
    bytes: Arc<[u8]>,
    card_id: Option<InvitationId>,
    card: Option<Arc<[u8]>>,
}

impl Held {
    fn total_bytes(&self) -> usize {
        self.bytes.len() + self.card.as_ref().map_or(0, |card| card.len())
    }
}

impl Snapshots {
    pub(super) fn prune(&mut self, now: Instant) {
        let expired: Vec<InvitationId> = self
            .held
            .iter()
            .filter(|(_, held)| held.expires <= now)
            .map(|(id, _)| *id)
            .collect();
        for id in expired {
            self.remove(&id);
        }
    }

    fn remove(&mut self, id: &InvitationId) -> bool {
        let Some(held) = self.held.remove(id) else {
            return false;
        };
        let size = held.total_bytes();
        self.bytes = self.bytes.saturating_sub(size);
        if let Some(card_id) = held.card_id {
            self.cards.remove(&card_id);
        }
        let source = source_key(held.address);
        let block = wide_key(held.address);
        self.counts_ip.remove(&source);
        self.counts_block.remove(&block);
        self.bytes_ip.remove_by(&source, size);
        self.bytes_block.remove_by(&block, size);
        true
    }

    pub(super) fn has_card(&self, card_id: &InvitationId, now: Instant) -> bool {
        self.reserved_cards.contains(card_id)
            || self
                .cards
                .get(card_id)
                .and_then(|snap_id| self.held.get(snap_id))
                .is_some_and(|held| held.expires > now)
    }

    fn can_fit(
        &self,
        address: IpAddr,
        id: &InvitationId,
        card_id: Option<&InvitationId>,
        size: usize,
        quota: Quota,
    ) -> bool {
        if self.held.contains_key(id) || self.reserved_ids.contains(id) {
            return false;
        }
        if card_id.is_some_and(|card_id| {
            self.cards.contains_key(card_id) || self.reserved_cards.contains(card_id)
        }) {
            return false;
        }
        if self.bytes.saturating_add(size) > quota.total_bytes {
            return false;
        }
        let source = source_key(address);
        let block = wide_key(address);
        self.counts_ip.get(&source) < quota.per_ip
            && self.counts_block.get(&block) < quota.per_block
            && self.bytes_ip.get(&source).saturating_add(size) <= quota.bytes_per_ip
            && self.bytes_block.get(&block).saturating_add(size) <= quota.bytes_per_block
    }

    fn reserve(
        &mut self,
        address: IpAddr,
        id: InvitationId,
        card_id: Option<InvitationId>,
        size: usize,
    ) {
        let source = source_key(address);
        let block = wide_key(address);
        self.bytes += size;
        self.counts_ip.add(source);
        self.counts_block.add(block);
        self.bytes_ip.add_by(source, size);
        self.bytes_block.add_by(block, size);
        self.uploads.add(source);
        self.reserved_ids.insert(id);
        if let Some(cid) = card_id {
            self.reserved_cards.insert(cid);
        }
    }

    fn release_reservation(
        &mut self,
        address: IpAddr,
        id: &InvitationId,
        card_id: Option<&InvitationId>,
        size: usize,
    ) {
        if !self.reserved_ids.remove(id) {
            return;
        }
        self.uploads.remove(&source_key(address));
        if let Some(cid) = card_id {
            self.reserved_cards.remove(cid);
        }
        self.bytes = self.bytes.saturating_sub(size);
        let source = source_key(address);
        let block = wide_key(address);
        self.counts_ip.remove(&source);
        self.counts_block.remove(&block);
        self.bytes_ip.remove_by(&source, size);
        self.bytes_block.remove_by(&block, size);
    }

    fn commit_reserved(
        &mut self,
        address: IpAddr,
        id: InvitationId,
        bytes: Vec<u8>,
        card: Option<(InvitationId, Vec<u8>)>,
        delete_hash: [u8; 32],
        expires: Instant,
    ) {
        self.reserved_ids.remove(&id);
        self.uploads.remove(&source_key(address));
        let (card_id, card_bytes) = match card {
            Some((cid, png)) => {
                self.reserved_cards.remove(&cid);
                self.cards.insert(cid, id);
                (Some(cid), Some(Arc::<[u8]>::from(png)))
            }
            None => (None, None),
        };
        self.held.insert(
            id,
            Held {
                expires,
                address,
                delete_hash,
                bytes: bytes.into(),
                card_id,
                card: card_bytes,
            },
        );
    }

    fn insert(
        &mut self,
        address: IpAddr,
        id: InvitationId,
        bytes: Vec<u8>,
        card: Option<(InvitationId, Vec<u8>)>,
        delete_hash: [u8; 32],
        expires: Instant,
    ) {
        let (card_id, card_bytes) = match card {
            Some((cid, png)) => (Some(cid), Some(Arc::<[u8]>::from(png))),
            None => (None, None),
        };
        let held = Held {
            expires,
            address,
            delete_hash,
            bytes: bytes.into(),
            card_id,
            card: card_bytes,
        };
        let size = held.total_bytes();
        let source = source_key(address);
        let block = wide_key(address);
        self.bytes += size;
        self.counts_ip.add(source);
        self.counts_block.add(block);
        self.bytes_ip.add_by(source, size);
        self.bytes_block.add_by(block, size);
        if let Some(cid) = card_id {
            self.cards.insert(cid, id);
        }
        self.held.insert(id, held);
    }

    pub(super) fn get(&self, id: &InvitationId, now: Instant) -> Option<Arc<[u8]>> {
        let held = self.held.get(id)?;
        (held.expires > now).then(|| Arc::clone(&held.bytes))
    }

    pub(super) fn card(&self, card_id: &InvitationId, now: Instant) -> Option<Arc<[u8]>> {
        let snap_id = self.cards.get(card_id)?;
        let held = self.held.get(snap_id)?;
        (held.expires > now)
            .then(|| held.card.as_ref().map(Arc::clone))
            .flatten()
    }
}

fn constant_time_eq(a: &[u8; 32], b: &[u8; 32]) -> bool {
    let mut diff = 0u8;
    for (x, y) in a.iter().zip(b.iter()) {
        diff |= std::hint::black_box(*x ^ *y);
    }
    std::hint::black_box(diff) == 0
}

impl Hub {
    /// Maximum static snapshot lifetime in seconds on this relay (`0` when off).
    #[must_use]
    pub fn static_share_max_secs(&self) -> u32 {
        if self.limits.max_static_share_bytes == 0 {
            return 0;
        }
        u32::try_from(self.limits.max_static_share_duration.as_secs()).unwrap_or(u32::MAX)
    }

    /// Atomically reserves per-IP, wide-block, and total snapshot quota for an
    /// in-flight upload of `total_bytes` under `id` (and optional `card_id`)
    /// before reading the body off the stream.
    #[must_use]
    pub fn reserve_static(
        self: &Arc<Self>,
        address: IpAddr,
        id: InvitationId,
        card_id: Option<InvitationId>,
        total_bytes: usize,
    ) -> Option<StaticReservation> {
        if self.static_share_max_secs() == 0 || total_bytes == 0 {
            return None;
        }
        let quota = Quota::for_hub(self);
        let now = Instant::now();
        let mut state = self.state();
        state.snapshots.prune(now);
        if card_id.is_some_and(|cid| state.cards.has(&cid, now)) {
            return None;
        }
        if !state
            .snapshots
            .can_fit(address, &id, card_id.as_ref(), total_bytes, quota)
        {
            return None;
        }
        // Even on token relays a single source cannot fill the 16 MiB
        // upload budget: at most four 1 MiB bodies plus their cards.
        if state.snapshots.uploads.get(&source_key(address)) >= 4 {
            return None;
        }
        state.snapshots.reserve(address, id, card_id, total_bytes);
        Some(StaticReservation {
            hub: Arc::clone(self),
            address,
            id,
            card_id,
            total_bytes,
            committed: false,
        })
    }

    /// Stores a sealed static snapshot (and optional PNG card) under `id` for
    /// `lifetime`. Returns `false` when disabled, lifetime exceeds this relay's
    /// cap, sizes are invalid, an id collides, or quotas are spent.
    pub fn publish_static(
        &self,
        address: IpAddr,
        id: InvitationId,
        bytes: Vec<u8>,
        card: Option<(InvitationId, Vec<u8>)>,
        delete_hash: [u8; 32],
        lifetime: Duration,
    ) -> bool {
        let max = self.limits.max_static_share_duration;
        if max.is_zero() || lifetime.is_zero() || lifetime > max {
            return false;
        }
        if bytes.is_empty() || bytes.len() > MAX_STATIC_SHARE {
            return false;
        }
        if let Some((_, ref png)) = card
            && (png.is_empty() || png.len() > MAX_CARD)
        {
            return false;
        }
        let total = bytes.len() + card.as_ref().map_or(0, |(_, png)| png.len());
        let card_id = card.as_ref().map(|(cid, _)| *cid);
        let quota = Quota::for_hub(self);
        let now = Instant::now();
        let mut state = self.state();
        state.snapshots.prune(now);
        if card_id.is_some_and(|cid| state.cards.has(&cid, now)) {
            return false;
        }
        if !state
            .snapshots
            .can_fit(address, &id, card_id.as_ref(), total, quota)
        {
            return false;
        }
        state
            .snapshots
            .insert(address, id, bytes, card, delete_hash, now + lifetime);
        true
    }

    /// Deletes a static snapshot (and its card) when `delete_token` matches its
    /// stored `delete_hash`.
    #[must_use]
    pub fn delete_static(&self, id: &InvitationId, delete_token: &DeleteToken) -> DeleteOutcome {
        let now = Instant::now();
        let mut state = self.state();
        state.snapshots.prune(now);
        let Some(held) = state.snapshots.held.get(id) else {
            return DeleteOutcome::NotFound;
        };
        let digest = static_delete_hash(delete_token);
        if !constant_time_eq(&digest, &held.delete_hash) {
            return DeleteOutcome::Denied;
        }
        state.snapshots.remove(id);
        DeleteOutcome::Deleted
    }

    /// The sealed static snapshot held under `id`, if not expired.
    #[must_use]
    pub fn snapshot(&self, id: &InvitationId) -> Option<Arc<[u8]>> {
        self.state().snapshots.get(id, Instant::now())
    }

    /// Removes expired static snapshots and reclaims their memory and quotas.
    pub fn sweep_expired_snapshots(&self) {
        self.state().snapshots.prune(Instant::now());
    }
}
