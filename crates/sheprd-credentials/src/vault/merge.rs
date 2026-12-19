//! Applying sync updates: each entry's version tree, who may write what,
//! which computers receive which entries, the delivery record set, and the
//! gap and expiry rules (`docs/mobile-secret-vault-plan.md`, Applying).
//! Every member that received the same updates holds the same trees and
//! picks the same heads, whatever order they arrived in.

use super::{
    model::{DeliveryRecord, DeliveryState, DeliveryTarget, Scope, SyncMode},
    sync::{EntryUpdate, OUTBOX_TTL_SECS, Revocation, TOMBSTONE_TTL_SECS, UpdateBody, Version},
};
use std::collections::{BTreeMap, BTreeSet};

/// The most updates one entry waits on a missing parent for.
const MAX_WAITING: usize = 256;

/// What kind of member wrote or receives an update.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Role {
    /// Holds the whole vault behind the biometric; writes any entry.
    Phone,
    /// Writes only entries scoped to itself alone, as proposals to phones.
    Desktop,
    /// A cloud VM or other computer with no person at it; writes nothing.
    Headless,
}

/// A fleet member, by device id.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Member {
    pub id: String,
    pub role: Role,
}

/// Why an update was refused. Refusals are final: the update is dropped.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum Rejection {
    // keep-sorted start
    #[error("a version's author must be the member that sent it")]
    AuthorMismatch,
    #[error("a version's counter must be exactly one more than its parent's")]
    CounterSkip,
    #[error("a desktop may only change entries scoped to itself alone")]
    DesktopScope,
    #[error("one version was sent with two different contents")]
    Equivocation,
    #[error("a headless computer cannot write vault entries")]
    HeadlessWriter,
    #[error("the delivery record's receipt does not verify")]
    InvalidReceipt,
    #[error("this computer is not in the entry's scope")]
    NotEntitled,
    #[error("a revocation older than what this computer holds")]
    StaleRevocation,
    #[error("too many updates are waiting on a missing parent")]
    TooManyWaiting,
    // keep-sorted end
}

/// Why a phone holds an update for the person's tap.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProposalReason {
    /// A desktop's change, shown with the desktop's name.
    FromDesktop,
    /// A new entry whose name another entry already has.
    NameConflict,
}

/// An update a phone shows and applies only after a tap.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PendingProposal {
    pub from: String,
    pub update: EntryUpdate,
    pub reason: ProposalReason,
}

/// What became of an update that was not refused.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Applied {
    /// Added to its tree.
    Applied,
    /// Already held.
    Duplicate,
    /// Its parent has not arrived yet; it waits.
    Waiting,
    /// Held for a tap on this phone.
    Staged,
    /// The entry was revoked here at or after this version.
    Revoked,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct WaitingUpdate {
    update: EntryUpdate,
    /// Set when the waiting update was written by a desktop so its parent's
    /// scope is checked again the moment that parent arrives.
    desktop_owner: Option<String>,
}

/// One entry's versions: winners, losers, and those waiting on a parent.
#[derive(Clone, Debug, Default)]
pub struct VersionTree {
    nodes: BTreeMap<Version, EntryUpdate>,
    waiting: BTreeMap<Version, Vec<WaitingUpdate>>,
}

impl VersionTree {
    /// Adds `update`, then any update that was waiting on it.
    pub fn insert(&mut self, update: EntryUpdate) -> Result<Applied, Rejection> {
        self.insert_with_owner(update, None)
    }

    pub(crate) fn insert_with_owner(
        &mut self,
        update: EntryUpdate,
        desktop_owner: Option<&str>,
    ) -> Result<Applied, Rejection> {
        let expected = update
            .parent
            .as_ref()
            .map_or(1, |parent| parent.counter + 1);
        if update.version.counter != expected {
            return Err(Rejection::CounterSkip);
        }
        if let Some(held) = self.nodes.get(&update.version) {
            return if *held == update {
                Ok(Applied::Duplicate)
            } else {
                Err(Rejection::Equivocation)
            };
        }
        if let Some(parent) = &update.parent
            && !self.nodes.contains_key(parent)
        {
            let total: usize = self.waiting.values().map(Vec::len).sum();
            let queue = self.waiting.entry(parent.clone()).or_default();
            if queue.iter().any(|queued| queued.update == update) {
                return Ok(Applied::Duplicate);
            }
            if total >= MAX_WAITING {
                return Err(Rejection::TooManyWaiting);
            }
            queue.push(WaitingUpdate {
                update,
                desktop_owner: desktop_owner.map(str::to_owned),
            });
            return Ok(Applied::Waiting);
        }
        let mut ready = vec![update];
        while let Some(next) = ready.pop() {
            if let Some(children) = self.waiting.remove(&next.version) {
                for child in children {
                    if let Some(owner) = &child.desktop_owner {
                        let allowed = next.body.scope().is_some_and(|scope| scope.is_only(owner));
                        if !allowed {
                            continue;
                        }
                    }
                    ready.push(child.update);
                }
            }
            // A waiting child that equivocates with a held version drops.
            if !self.nodes.contains_key(&next.version) {
                self.nodes.insert(next.version.clone(), next);
            }
        }
        Ok(Applied::Applied)
    }

    /// Restores a previously compacted head directly into the tree without
    /// requiring its pruned ancestors.
    pub fn restore_checkpoint(&mut self, update: EntryUpdate) {
        self.nodes.entry(update.version.clone()).or_insert(update);
    }

    /// Every update currently waiting on a missing parent, along with the
    /// sender role needed to re-enforce desktop scope checks when the parent
    /// arrives.
    #[must_use]
    pub fn waiting_updates(&self) -> Vec<(&EntryUpdate, Role)> {
        self.waiting
            .values()
            .flatten()
            .map(|waiting| {
                let role = if waiting.desktop_owner.is_some() {
                    Role::Desktop
                } else {
                    Role::Phone
                };
                (&waiting.update, role)
            })
            .collect()
    }

    /// Versions no other version names as parent, highest last.
    #[must_use]
    pub fn heads(&self) -> Vec<&Version> {
        let parents: BTreeSet<&Version> = self
            .nodes
            .values()
            .filter_map(|u| u.parent.as_ref())
            .collect();
        self.nodes.keys().filter(|v| !parents.contains(v)).collect()
    }

    /// The current value: the head with the highest `(counter, member)`.
    #[must_use]
    pub fn winner(&self) -> Option<&EntryUpdate> {
        self.heads()
            .last()
            .and_then(|version| self.nodes.get(*version))
    }

    /// Heads that lost, which a phone shows for the person to pick.
    #[must_use]
    pub fn losing_heads(&self) -> Vec<&EntryUpdate> {
        let mut heads = self.heads();
        heads.pop();
        heads
            .into_iter()
            .filter_map(|v| self.nodes.get(v))
            .collect()
    }

    #[must_use]
    pub fn get(&self, version: &Version) -> Option<&EntryUpdate> {
        self.nodes.get(version)
    }

    /// The highest counter held or waiting, `None` for an empty tree.
    #[must_use]
    pub fn max_counter(&self) -> Option<u64> {
        self.nodes
            .keys()
            .map(|version| version.counter)
            .chain(
                self.waiting
                    .values()
                    .flatten()
                    .map(|waiting| waiting.update.version.counter),
            )
            .max()
    }

    #[must_use]
    pub fn len(&self) -> usize {
        self.nodes.len()
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.nodes.is_empty()
    }
}

/// Checks a delivery record's receipt against the named computer's device
/// key, which the fleet knows.
pub trait ReceiptVerifier {
    fn verify(&self, computer: &str, payload: &[u8], receipt: &str) -> bool;
}

/// Delivery records keyed by location, merged as a set: concurrent
/// deliveries to different places all stay; at one place the highest
/// generation wins, and a removal beats the write of its own generation.
#[derive(Clone, Debug, Default)]
pub struct DeliverySet {
    records: BTreeMap<(String, String, DeliveryTarget, String), DeliveryRecord>,
}

impl DeliverySet {
    /// Merges `record` once its receipt verifies: true when it changed
    /// what this set holds.
    pub fn merge(
        &mut self,
        record: DeliveryRecord,
        verifier: &dyn ReceiptVerifier,
    ) -> Result<bool, Rejection> {
        let receipt = record.receipt.as_deref().ok_or(Rejection::InvalidReceipt)?;
        if !verifier.verify(&record.computer, &record.signed_payload(), receipt) {
            return Err(Rejection::InvalidReceipt);
        }
        let key = (
            record.entry_id.clone(),
            record.computer.clone(),
            record.target.clone(),
            record.dest.clone(),
        );
        let newer = self.records.get(&key).is_none_or(|held| {
            record.generation > held.generation
                || (record.generation == held.generation
                    && held.state == DeliveryState::Written
                    && record.state == DeliveryState::Removed)
        });
        if newer {
            self.records.insert(key, record);
        }
        Ok(newer)
    }

    /// Every location, written or removed.
    pub fn records(&self) -> impl Iterator<Item = &DeliveryRecord> {
        self.records.values()
    }

    /// Places that still hold `entry_id`, for "update everywhere".
    pub fn live(&self, entry_id: &str) -> impl Iterator<Item = &DeliveryRecord> {
        self.records
            .values()
            .filter(move |r| r.entry_id == entry_id && r.state == DeliveryState::Written)
    }
}

/// Where an update goes for one recipient.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Route {
    Send,
    /// The entry's scope left this computer: send a revocation instead.
    Revoke,
    Skip,
}

/// Whether `update` goes to `recipient`, given the scope the entry had
/// before it (`previous`). Phones receive every entry; a computer only
/// entries whose scope covers it, and a revocation when the scope drops it.
#[must_use]
pub fn route_update(update: &EntryUpdate, previous: Option<&Scope>, recipient: &Member) -> Route {
    if let UpdateBody::Upsert { sync, .. } = &update.body {
        match sync {
            SyncMode::LocalOnly => return Route::Skip,
            // Only the broker reference follows normal scope and revocation.
            SyncMode::BrokeredLease { .. } if !update.body.valid_lease() => return Route::Skip,
            SyncMode::Replicate | SyncMode::BrokeredLease { .. } => {}
        }
    }
    if recipient.role == Role::Phone {
        return Route::Send;
    }
    let covered_before = previous.is_some_and(|scope| scope.covers(&recipient.id));
    match update.body.scope() {
        Some(scope) if scope.covers(&recipient.id) => Route::Send,
        Some(_) if covered_before => Route::Revoke,
        Some(_) => Route::Skip,
        None if covered_before => Route::Send,
        None => Route::Skip,
    }
}

/// What a writer's next sequence number says.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SeqOutcome {
    InOrder,
    Duplicate,
    /// Updates are missing: ask for a resync.
    Gap {
        expected: u64,
    },
}

/// Each writer's last sequence number seen.
#[derive(Clone, Debug, Default)]
pub struct SequenceTracker {
    last: BTreeMap<String, u64>,
}

impl SequenceTracker {
    pub fn observe(&mut self, writer: &str, sequence: u64) -> SeqOutcome {
        let expected = self.last.get(writer).map_or(1, |last| last + 1);
        if sequence < expected {
            return SeqOutcome::Duplicate;
        }
        if sequence > expected {
            return SeqOutcome::Gap { expected };
        }
        self.last.insert(writer.to_owned(), sequence);
        SeqOutcome::InOrder
    }

    /// Accepts `sequence` as the writer's latest, after a resync.
    pub fn reset(&mut self, writer: &str, sequence: u64) {
        self.last.insert(writer.to_owned(), sequence);
    }
}

/// What a member returning after `away_secs` must do.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Resync {
    None,
    /// Outboxes may have dropped updates: ask for a full snapshot.
    Snapshot,
    /// Tombstones may be gone too: discard the vault, then resync.
    Discard,
}

#[must_use]
pub fn resync_needed(away_secs: u64) -> Resync {
    if away_secs > TOMBSTONE_TTL_SECS {
        Resync::Discard
    } else if away_secs > OUTBOX_TTL_SECS {
        Resync::Snapshot
    } else {
        Resync::None
    }
}

/// One member's view of the synced vault.
#[derive(Debug)]
pub struct Replica {
    me: Member,
    trees: BTreeMap<String, VersionTree>,
    revoked: BTreeMap<String, Revocation>,
    proposals: Vec<PendingProposal>,
    pub deliveries: DeliverySet,
}

impl Replica {
    #[must_use]
    pub fn new(me: Member) -> Self {
        Self {
            me,
            trees: BTreeMap::new(),
            revoked: BTreeMap::new(),
            proposals: Vec::new(),
            deliveries: DeliverySet::default(),
        }
    }

    /// Applies `update` from the member `from`, under the role rules.
    pub fn apply(&mut self, from: &Member, update: EntryUpdate) -> Result<Applied, Rejection> {
        if update.version.member != from.id {
            return Err(Rejection::AuthorMismatch);
        }
        match from.role {
            Role::Headless => return Err(Rejection::HeadlessWriter),
            Role::Desktop => self.check_desktop(from, &update)?,
            Role::Phone => {}
        }
        if let Some(revoked) = self.revoked.get(&update.entry_id)
            && update.version <= revoked.version
        {
            return Ok(Applied::Revoked);
        }
        if self.me.role != Role::Phone
            && let Some(scope) = update.body.scope()
            && !scope.covers(&self.me.id)
        {
            return Err(Rejection::NotEntitled);
        }
        if self.me.role == Role::Phone {
            let reason = if from.role == Role::Desktop {
                Some(ProposalReason::FromDesktop)
            } else if self.name_taken(&update) {
                Some(ProposalReason::NameConflict)
            } else {
                None
            };
            if let Some(reason) = reason {
                let proposal = PendingProposal {
                    from: from.id.clone(),
                    update,
                    reason,
                };
                if !self.proposals.contains(&proposal) {
                    self.proposals.push(proposal);
                }
                return Ok(Applied::Staged);
            }
        }
        let desktop_owner = (from.role == Role::Desktop).then_some(from.id.as_str());
        self.trees
            .entry(update.entry_id.clone())
            .or_default()
            .insert_with_owner(update, desktop_owner)
    }

    /// Applies the proposal at `index` after the person's tap.
    pub fn accept_proposal(&mut self, index: usize) -> Option<Result<Applied, Rejection>> {
        (index < self.proposals.len()).then(|| {
            let proposal = self.proposals.remove(index);
            let desktop_owner =
                (proposal.reason == ProposalReason::FromDesktop).then_some(proposal.from.as_str());
            if let Some(owner) = desktop_owner {
                let from = Member {
                    id: owner.to_owned(),
                    role: Role::Desktop,
                };
                self.check_desktop(&from, &proposal.update)?;
            }
            self.trees
                .entry(proposal.update.entry_id.clone())
                .or_default()
                .insert_with_owner(proposal.update, desktop_owner)
        })
    }

    /// Drops the proposal at `index`; the phone keeps what it had.
    pub fn reject_proposal(&mut self, index: usize) -> Option<PendingProposal> {
        (index < self.proposals.len()).then(|| self.proposals.remove(index))
    }

    #[must_use]
    pub fn proposals(&self) -> &[PendingProposal] {
        &self.proposals
    }

    /// Deletes the entry here because its scope no longer covers this
    /// computer, and remembers the version so it cannot come back.
    ///
    /// Only a phone narrows a scope, so only a phone's revocation counts,
    /// signed in its own name; a phone holds every entry and never takes
    /// one. Its version must follow what this computer holds: never zero,
    /// never older than the entry's current version or an earlier
    /// revocation, and, while a tree is held, at most one past its highest
    /// counter, so a forged `u64::MAX` cannot bury the entry for good.
    pub fn revoke(&mut self, from: &Member, revocation: Revocation) -> Result<(), Rejection> {
        match from.role {
            Role::Headless => return Err(Rejection::HeadlessWriter),
            Role::Desktop => return Err(Rejection::DesktopScope),
            Role::Phone => {}
        }
        if revocation.version.member != from.id {
            return Err(Rejection::AuthorMismatch);
        }
        if self.me.role == Role::Phone {
            return Err(Rejection::NotEntitled);
        }
        let counter = revocation.version.counter;
        if counter == 0 {
            return Err(Rejection::CounterSkip);
        }
        if self
            .revoked
            .get(&revocation.entry_id)
            .is_some_and(|held| revocation.version <= held.version)
        {
            return Err(Rejection::StaleRevocation);
        }
        if let Some(tree) = self.trees.get(&revocation.entry_id) {
            if tree
                .winner()
                .is_some_and(|winner| revocation.version < winner.version)
            {
                return Err(Rejection::StaleRevocation);
            }
            if tree
                .max_counter()
                .is_some_and(|max| counter > max.saturating_add(1))
            {
                return Err(Rejection::CounterSkip);
            }
        }
        self.trees.remove(&revocation.entry_id);
        self.revoked.insert(revocation.entry_id.clone(), revocation);
        Ok(())
    }

    #[must_use]
    pub fn tree(&self, entry_id: &str) -> Option<&VersionTree> {
        self.trees.get(entry_id)
    }

    /// Restores a compacted head written by a previous session.
    pub fn restore_checkpoint(&mut self, update: EntryUpdate) {
        self.trees
            .entry(update.entry_id.clone())
            .or_default()
            .restore_checkpoint(update);
    }

    /// Restores an update that was waiting on a missing parent when history
    /// was compacted, keeping desktop ownership intact without re-staging
    /// already-accepted proposals.
    pub fn restore_waiting(&mut self, from: &Member, update: EntryUpdate) {
        if update.version.member != from.id || from.role == Role::Headless {
            return;
        }
        let desktop_owner = (from.role == Role::Desktop).then_some(from.id.as_str());
        let _ = self
            .trees
            .entry(update.entry_id.clone())
            .or_default()
            .insert_with_owner(update, desktop_owner);
    }

    /// Restores a compacted revocation written by a previous session.
    pub fn restore_revocation(&mut self, revocation: Revocation) {
        if self.me.role == Role::Phone {
            return;
        }
        self.trees.remove(&revocation.entry_id);
        self.revoked.insert(revocation.entry_id.clone(), revocation);
    }

    /// Every active head (winner and losing heads) across all trees.
    #[must_use]
    pub fn all_heads(&self) -> Vec<&EntryUpdate> {
        self.trees
            .values()
            .flat_map(|tree| {
                tree.heads()
                    .into_iter()
                    .filter_map(|version| tree.get(version))
            })
            .collect()
    }

    /// Every update currently waiting on a missing parent across all trees.
    #[must_use]
    pub fn waiting_updates(&self) -> Vec<(&EntryUpdate, Role)> {
        self.trees
            .values()
            .flat_map(VersionTree::waiting_updates)
            .collect()
    }

    /// Every remembered revocation.
    pub fn revocations(&self) -> impl Iterator<Item = &Revocation> {
        self.revoked.values()
    }

    /// Each entry's winning update.
    pub fn winners(&self) -> impl Iterator<Item = &EntryUpdate> {
        self.trees.values().filter_map(VersionTree::winner)
    }

    /// Forgets deletions and revocations older than a year.
    pub fn prune(&mut self, now: u64) {
        let expired = |at: u64| now.saturating_sub(at) > TOMBSTONE_TTL_SECS;
        self.trees.retain(|_, tree| {
            !matches!(tree.winner().map(|u| &u.body), Some(UpdateBody::Tombstone { at }) if expired(*at))
        });
        self.revoked.retain(|_, revocation| !expired(revocation.at));
    }

    /// A desktop may change only entries scoped to itself alone, before
    /// and after the change.
    fn check_desktop(&self, from: &Member, update: &EntryUpdate) -> Result<(), Rejection> {
        if update
            .body
            .scope()
            .is_some_and(|scope| !scope.is_only(&from.id))
        {
            return Err(Rejection::DesktopScope);
        }
        match &update.parent {
            None => {
                if update.body.scope().is_none() {
                    return Err(Rejection::DesktopScope);
                }
                if let Some(winner) = self
                    .trees
                    .get(&update.entry_id)
                    .and_then(VersionTree::winner)
                    && !winner
                        .body
                        .scope()
                        .is_some_and(|scope| scope.is_only(&from.id))
                {
                    return Err(Rejection::DesktopScope);
                }
            }
            Some(parent_version) => {
                if let Some(parent) = self
                    .trees
                    .get(&update.entry_id)
                    .and_then(|tree| tree.get(parent_version))
                {
                    let allowed = parent
                        .body
                        .scope()
                        .is_some_and(|scope| scope.is_only(&from.id));
                    if !allowed {
                        return Err(Rejection::DesktopScope);
                    }
                }
            }
        }
        Ok(())
    }

    /// Whether `update` creates an entry whose name another entry has.
    fn name_taken(&self, update: &EntryUpdate) -> bool {
        let UpdateBody::Upsert { name, .. } = &update.body else {
            return false;
        };
        update.parent.is_none()
            && self.trees.iter().any(|(id, tree)| {
                *id != update.entry_id
                    && matches!(tree.winner().map(|u| &u.body), Some(UpdateBody::Upsert { name: held, .. }) if held == name)
            })
    }
}
