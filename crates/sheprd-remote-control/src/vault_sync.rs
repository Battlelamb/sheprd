//! The daemon's vault outbox (`docs/mobile-secret-vault-plan.md`, Syncing
//! between devices > Carrying): sealed updates kept per recipient in
//! `STATE_DIR/vault/outbox` until the recipient pulls and acknowledges
//! them.
//!
//! The daemon never opens them: it sees sender, recipient, sequence,
//! kind, and size. Each recipient keeps at most [`MAX_RECIPIENT_BYTES`]
//! for at most [`TTL_SECS`]; the oldest go first when a new one does not
//! fit, and a pull from before what went says `resync_required`, as does
//! a gap in a sender's sequence. With fleet state, an envelope from or to
//! a member the fleet does not list (or a recipient without a vault key)
//! is dropped, and so is everything kept for or from a removed member.
//! Ciphertext is never logged. The outbox also holds the [`LeaseBroker`]
//! (`lease`), which lends short-lived access tokens for the entries whose
//! refresh token this daemon owns.

mod disk;
pub(crate) mod lease;

use crate::control::{
    fleet::{MemberId, State as FleetState},
    vault::sync::{
        EnvelopeError, MAX_PULL_BYTES, MAX_PULL_ENVELOPES, SyncEnvelope, SyncPullReply,
        SyncPushReply,
    },
};
use disk::{Item, Mailbox};
pub(crate) use lease::LeaseBroker;
use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
    sync::{Mutex, MutexGuard, PoisonError},
};

/// What one recipient's mailbox holds at most, in decoded ciphertext.
pub(crate) const MAX_RECIPIENT_BYTES: usize = 64 * 1024 * 1024;
/// How long an envelope waits, from when this daemon took it.
pub(crate) const TTL_SECS: u64 = 30 * 24 * 60 * 60;
/// Envelopes one mailbox holds at most, whatever their size.
pub(crate) const MAX_RECIPIENT_ENVELOPES: usize = 8192;
/// Mailboxes one daemon keeps at most: every live member.
pub(crate) const MAX_RECIPIENTS: usize = crate::control::vault::sync::MAX_SENDERS;

#[derive(Debug, thiserror::Error)]
pub(crate) enum Error {
    #[error("{0}")]
    Envelope(#[from] EnvelopeError),
    #[error("could not use the vault outbox at {path}")]
    Io {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("the vault outbox file {path} is unreadable")]
    Format {
        path: PathBuf,
        #[source]
        source: serde_json::Error,
    },
}

impl Error {
    fn io(path: &Path, source: std::io::Error) -> Self {
        Self::Io {
            path: path.to_path_buf(),
            source,
        }
    }

    /// Whether the caller sent something wrong, rather than this daemon
    /// failing.
    pub(crate) fn is_request(&self) -> bool {
        matches!(self, Self::Envelope(_))
    }
}

/// Who may send and receive, as the fleet says; none without fleet state.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub(crate) struct Members {
    /// Live members: who may send.
    pub(crate) live: BTreeSet<MemberId>,
    /// Live members with a vault key: who may receive.
    pub(crate) recipients: BTreeSet<MemberId>,
}

impl Members {
    pub(crate) fn of(state: &FleetState) -> Self {
        Self {
            live: state.members.keys().copied().collect(),
            recipients: state.vault_keys.keys().copied().collect(),
        }
    }
}

/// The outbox, one mailbox per recipient.
pub(crate) struct Outbox {
    /// `STATE_DIR/vault/outbox`, owner only, made by the first push.
    root: PathBuf,
    /// Held across each change, so a mailbox's index matches its files.
    lock: Mutex<()>,
    /// Lends access tokens for the entries this daemon refreshes.
    lease: LeaseBroker,
}

impl Outbox {
    pub(crate) fn new(state_dir: &Path) -> Self {
        Self {
            root: state_dir.join("vault").join("outbox"),
            lock: Mutex::default(),
            lease: LeaseBroker::default(),
        }
    }

    pub(crate) fn lease(&self) -> &LeaseBroker {
        &self.lease
    }

    fn lock(&self) -> MutexGuard<'_, ()> {
        self.lock.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Keeps `envelopes` for their recipients. Blocking.
    pub(crate) fn push(
        &self,
        envelopes: Vec<SyncEnvelope>,
        members: Option<&Members>,
        now_secs: u64,
    ) -> Result<SyncPushReply, Error> {
        let mut checked = Vec::with_capacity(envelopes.len());
        for envelope in envelopes {
            let bytes = envelope.check()?;
            checked.push((envelope.sender()?, envelope.recipient()?, bytes, envelope));
        }
        let _lock = self.lock();
        if let Some(members) = members {
            self.prune(members)?;
        }
        let mut reply = SyncPushReply::default();
        let mut by_recipient: BTreeMap<MemberId, Vec<(MemberId, usize, SyncEnvelope)>> =
            BTreeMap::new();
        for (sender, recipient, bytes, envelope) in checked {
            let known = members.is_none_or(|members| {
                members.live.contains(&sender) && members.recipients.contains(&recipient)
            });
            if known {
                by_recipient
                    .entry(recipient)
                    .or_default()
                    .push((sender, bytes, envelope));
            } else {
                reply.dropped_unknown_recipient += 1;
            }
        }
        let mut held: BTreeSet<MemberId> = disk::recipients(&self.root)?.into_iter().collect();
        for (recipient, envelopes) in by_recipient {
            if !held.contains(&recipient) && held.len() >= MAX_RECIPIENTS {
                reply.dropped_unknown_recipient += envelopes.len();
                continue;
            }
            held.insert(recipient);
            let dir = disk::recipient_dir(&self.root, &recipient);
            let mut mailbox = disk::load(&dir)?;
            expire(&mut mailbox, now_secs);
            for (sender, bytes, envelope) in envelopes {
                let sender = sender.to_string();
                let acked = mailbox.acked.get(&sender).copied().unwrap_or(0);
                let present = mailbox.items.iter().any(|item| {
                    item.id == envelope.id || (item.sender == sender && item.seq == envelope.seq)
                });
                if envelope.seq <= acked || present {
                    reply.duplicate += 1;
                    continue;
                }
                disk::write_envelope(&dir, &envelope)?;
                let item = Item {
                    id: envelope.id,
                    sender,
                    seq: envelope.seq,
                    received_secs: now_secs,
                    bytes,
                };
                let at = mailbox
                    .items
                    .partition_point(|kept| (&kept.sender, kept.seq) < (&item.sender, item.seq));
                mailbox.items.insert(at, item);
                reply.accepted += 1;
            }
            evict(&mut mailbox);
            disk::save(&dir, &mailbox)?;
        }
        if reply.accepted + reply.duplicate + reply.dropped_unknown_recipient > 0 {
            tracing::debug!(
                accepted = reply.accepted,
                duplicate = reply.duplicate,
                dropped = reply.dropped_unknown_recipient,
                "vault sync push"
            );
        }
        Ok(reply)
    }

    /// What waits for `recipient` after `after_seq` per sender, and
    /// whether it should ask for a snapshot. Blocking.
    pub(crate) fn pull(
        &self,
        recipient: &MemberId,
        after_seq: &BTreeMap<MemberId, u64>,
        members: Option<&Members>,
        now_secs: u64,
    ) -> Result<SyncPullReply, Error> {
        let _lock = self.lock();
        if let Some(members) = members {
            self.prune(members)?;
            if !members.recipients.contains(recipient) {
                return Ok(SyncPullReply::default());
            }
        }
        let dir = disk::recipient_dir(&self.root, recipient);
        let mut mailbox = disk::load(&dir)?;
        if expire(&mut mailbox, now_secs) {
            disk::save(&dir, &mailbox)?;
        }
        let after = |sender: &str| {
            MemberId::from_hex(sender)
                .and_then(|id| after_seq.get(&id).copied())
                .unwrap_or(0)
        };
        let mut reply = SyncPullReply {
            resync_required: mailbox
                .lost
                .iter()
                .any(|(sender, lost)| *lost > after(sender)),
            ..SyncPullReply::default()
        };
        // Items are in sender then sequence order: each sender's must
        // follow on from where the recipient is, one by one.
        let mut next: BTreeMap<&str, u64> = BTreeMap::new();
        let mut bytes = 0usize;
        for item in &mailbox.items {
            let from = after(&item.sender);
            if item.seq <= from {
                continue;
            }
            let expected = next.entry(&item.sender).or_insert(from + 1);
            if item.seq != *expected {
                reply.resync_required = true;
            }
            *expected = item.seq + 1;
            let full = reply.envelopes.len() >= MAX_PULL_ENVELOPES
                || (!reply.envelopes.is_empty() && bytes + item.bytes > MAX_PULL_BYTES);
            if full {
                reply.more = true;
                continue;
            }
            bytes += item.bytes;
            reply.envelopes.push(disk::read_envelope(&dir, item)?);
        }
        Ok(reply)
    }

    /// Frees what `recipient` applied through `through_seq` per sender,
    /// and remembers it so those envelopes are not taken again. Blocking.
    pub(crate) fn ack(
        &self,
        recipient: &MemberId,
        through_seq: &BTreeMap<MemberId, u64>,
        members: Option<&Members>,
    ) -> Result<usize, Error> {
        let _lock = self.lock();
        if let Some(members) = members {
            self.prune(members)?;
            if !members.recipients.contains(recipient) {
                return Ok(0);
            }
        }
        let dir = disk::recipient_dir(&self.root, recipient);
        let mut mailbox = disk::load(&dir)?;
        // No mailbox, no new one: an acknowledgement makes no room here.
        if mailbox == Mailbox::default() {
            return Ok(0);
        }
        let before = mailbox.items.len();
        for (sender, through) in through_seq {
            let sender = sender.to_string();
            let acked = mailbox.acked.entry(sender.clone()).or_insert(0);
            *acked = (*acked).max(*through);
            mailbox
                .items
                .retain(|item| item.sender != sender || item.seq > *through);
        }
        // What was lost before the recipient's own point no longer matters.
        let acked = mailbox.acked.clone();
        mailbox
            .lost
            .retain(|sender, lost| acked.get(sender).is_none_or(|through| through < lost));
        let freed = before - mailbox.items.len();
        disk::save(&dir, &mailbox)?;
        Ok(freed)
    }

    /// Drops the mailboxes of members no longer able to receive, and what
    /// members no longer live sent.
    fn prune(&self, members: &Members) -> Result<(), Error> {
        for recipient in disk::recipients(&self.root)? {
            let dir = disk::recipient_dir(&self.root, &recipient);
            if !members.recipients.contains(&recipient) {
                disk::remove(&dir)?;
                continue;
            }
            let mut mailbox = disk::load(&dir)?;
            let live = |sender: &String| {
                MemberId::from_hex(sender).is_some_and(|id| members.live.contains(&id))
            };
            let before = (mailbox.items.len(), mailbox.acked.len(), mailbox.lost.len());
            mailbox.items.retain(|item| live(&item.sender));
            mailbox.acked.retain(|sender, _| live(sender));
            mailbox.lost.retain(|sender, _| live(sender));
            if before != (mailbox.items.len(), mailbox.acked.len(), mailbox.lost.len()) {
                disk::save(&dir, &mailbox)?;
            }
        }
        Ok(())
    }
}

/// Drops envelopes older than [`TTL_SECS`]; whether any went.
fn expire(mailbox: &mut Mailbox, now_secs: u64) -> bool {
    let (gone, kept): (Vec<Item>, Vec<Item>) = std::mem::take(&mut mailbox.items)
        .into_iter()
        .partition(|item| now_secs.saturating_sub(item.received_secs) > TTL_SECS);
    mailbox.items = kept;
    gone.iter().for_each(|item| lose(mailbox, item));
    !gone.is_empty()
}

/// Drops the oldest envelopes until the mailbox fits its bounds.
fn evict(mailbox: &mut Mailbox) {
    let mut bytes = mailbox.bytes();
    while bytes > MAX_RECIPIENT_BYTES || mailbox.items.len() > MAX_RECIPIENT_ENVELOPES {
        let Some(oldest) = mailbox
            .items
            .iter()
            .enumerate()
            .min_by_key(|(_, item)| (item.received_secs, item.seq, item.sender.clone()))
            .map(|(at, _)| at)
        else {
            break;
        };
        let item = mailbox.items.remove(oldest);
        bytes -= item.bytes;
        lose(mailbox, &item);
    }
}

fn lose(mailbox: &mut Mailbox, item: &Item) {
    let lost = mailbox.lost.entry(item.sender.clone()).or_insert(0);
    *lost = (*lost).max(item.seq);
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests;
