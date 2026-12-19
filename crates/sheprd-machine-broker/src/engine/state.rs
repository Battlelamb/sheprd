//! In-memory lease table, preemption tombstones, and priority wait queue.

use crate::{Error, Result, audit::AuditLog};
use sheprd_machine_broker_client::protocol::{LeaseId, LeaseInfo, LeaseRole, LeaseSummary, Owner};
use std::{
    collections::{BTreeMap, BTreeSet, HashMap, VecDeque},
    time::{Duration, Instant},
};

pub(super) const MAX_DRIVER_LEASES: usize = 64;
pub(super) const MAX_WATCHERS_PER_MACHINE: usize = 32;
const MAX_PREEMPTED_TOMBSTONES: usize = 256;
const MAX_WAITERS: usize = 128;

#[derive(Clone, Debug)]
pub(super) struct ActiveLease {
    pub(super) id: LeaseId,
    pub(super) machine: String,
    pub(super) owner: Owner,
    pub(super) role: LeaseRole,
    pub(super) disposable: bool,
    pub(super) source_image: Option<String>,
    pub(super) ttl: Duration,
    pub(super) expires_at: Instant,
    pub(super) paused_for_human: Option<String>,
}

impl ActiveLease {
    pub(super) fn remaining_seconds(&self, now: Instant) -> u64 {
        self.expires_at.saturating_duration_since(now).as_secs()
    }

    pub(super) fn to_info(&self, now: Instant) -> LeaseInfo {
        LeaseInfo {
            lease_id: self.id.clone(),
            machine: self.machine.clone(),
            owner: self.owner.clone(),
            role: self.role,
            disposable: self.disposable,
            source_image: self.source_image.clone(),
            expires_in_seconds: self.remaining_seconds(now),
            paused_for_human: self.paused_for_human.clone(),
        }
    }

    pub(super) fn to_summary(&self, now: Instant) -> LeaseSummary {
        LeaseSummary {
            owner: self.owner.clone(),
            role: self.role,
            disposable: self.disposable,
            source_image: self.source_image.clone(),
            expires_in_seconds: self.remaining_seconds(now),
            paused_for_human: self.paused_for_human.clone(),
        }
    }
}

#[derive(Clone, Debug)]
pub(super) struct LeaseLocator {
    pub(super) machine: String,
    pub(super) role: LeaseRole,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum WaitTarget {
    Machine(String),
    Capacity,
}

#[derive(Clone, Debug)]
struct Waiter {
    seq: u64,
    priority: u8,
    target: WaitTarget,
}

#[derive(Default)]
pub(super) struct LeaseState {
    pub(super) drivers: BTreeMap<String, ActiveLease>,
    pub(super) watchers: BTreeMap<String, Vec<ActiveLease>>,
    pub(super) by_id: HashMap<LeaseId, LeaseLocator>,
    /// Recently preempted lease IDs with reason, so displaced agents receive a
    /// typed `Preempted` refusal instead of a generic expiry error.
    preempted: VecDeque<(LeaseId, String)>,
    /// Names currently being cloned from an image so concurrent claims never collide.
    pub(super) pending_clones: BTreeSet<String>,
    /// Disposable machines that should be deleted when their lease ends.
    pub(super) disposable_machines: HashMap<String, Option<String>>,
    waiters: Vec<Waiter>,
    next_wait_seq: u64,
    pub(super) audit: AuditLog,
}

impl LeaseState {
    pub(super) fn prune_expired(&mut self, now: Instant) -> Vec<String> {
        let mut expired_disposable = Vec::new();
        let expired_drivers: Vec<String> = self
            .drivers
            .iter()
            .filter(|(_, lease)| lease.expires_at <= now)
            .map(|(name, _)| name.clone())
            .collect();
        for name in expired_drivers {
            if let Some(lease) = self.drivers.remove(&name) {
                self.by_id.remove(&lease.id);
                self.audit.record(
                    "lease_expired",
                    Some(name.clone()),
                    Some(lease.owner),
                    "expired",
                );
                if lease.disposable {
                    self.disposable_machines.remove(&name);
                    expired_disposable.push(name);
                }
            }
        }

        let watcher_machines: Vec<String> = self.watchers.keys().cloned().collect();
        for machine in watcher_machines {
            if let Some(list) = self.watchers.get_mut(&machine) {
                let mut kept = Vec::with_capacity(list.len());
                for lease in list.drain(..) {
                    if lease.expires_at <= now {
                        self.by_id.remove(&lease.id);
                    } else {
                        kept.push(lease);
                    }
                }
                if kept.is_empty() {
                    self.watchers.remove(&machine);
                } else {
                    *list = kept;
                }
            }
        }
        expired_disposable
    }

    pub(super) fn lookup_preempted(&self, lease_id: &LeaseId) -> Option<&str> {
        self.preempted
            .iter()
            .rev()
            .find(|(id, _)| id == lease_id)
            .map(|(_, reason)| reason.as_str())
    }

    pub(super) fn record_preempted(&mut self, lease_id: LeaseId, reason: String) {
        if self.preempted.len() >= MAX_PREEMPTED_TOMBSTONES {
            self.preempted.pop_front();
        }
        self.preempted.push_back((lease_id, reason));
    }

    pub(super) fn find_lease_mut(&mut self, lease_id: &LeaseId) -> Result<&mut ActiveLease> {
        if let Some(reason) = self.lookup_preempted(lease_id) {
            return Err(Error::Preempted(reason.to_owned()));
        }
        let locator = self
            .by_id
            .get(lease_id)
            .cloned()
            .ok_or(Error::LeaseExpired)?;
        match locator.role {
            LeaseRole::Driver => self
                .drivers
                .get_mut(&locator.machine)
                .filter(|lease| lease.id == *lease_id)
                .ok_or(Error::LeaseExpired),
            LeaseRole::Watcher => self
                .watchers
                .get_mut(&locator.machine)
                .and_then(|list| list.iter_mut().find(|lease| lease.id == *lease_id))
                .ok_or(Error::LeaseExpired),
        }
    }

    pub(super) fn enqueue_waiter(&mut self, priority: u8, target: WaitTarget) -> Result<u64> {
        if self.waiters.len() >= MAX_WAITERS {
            return Err(Error::Busy("broker wait queue is full".into()));
        }
        self.next_wait_seq = self.next_wait_seq.saturating_add(1);
        let seq = self.next_wait_seq;
        self.waiters.push(Waiter {
            seq,
            priority,
            target,
        });
        Ok(seq)
    }

    pub(super) fn remove_waiter(&mut self, seq: u64) {
        self.waiters.retain(|waiter| waiter.seq != seq);
    }

    /// True if `seq` has the highest priority (and earliest sequence within
    /// that priority) among all waiters for `target`.
    pub(super) fn is_front_waiter(&self, seq: u64, target: &WaitTarget) -> bool {
        self.waiters
            .iter()
            .filter(|waiter| waiter.target == *target)
            .max_by(|a, b| a.priority.cmp(&b.priority).then_with(|| b.seq.cmp(&a.seq)))
            .is_some_and(|best| best.seq == seq)
    }
}
