//! In-memory lease table, preemption tombstones, in-flight guards, pending
//! clone/delete reservations, and priority wait queue.

use crate::{Error, Result, audit::AuditLog};
use sheprd_machine_broker_client::protocol::{
    BrokerSettings, LeaseId, LeaseInfo, LeaseRole, LeaseSummary, NetworkPolicy, Owner,
};
use std::{
    collections::{BTreeMap, BTreeSet, HashMap, VecDeque},
    path::PathBuf,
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
    pub(super) network: NetworkPolicy,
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
    preempted: Option<String>,
}

#[derive(Default)]
pub(super) struct LeaseState {
    pub(super) drivers: BTreeMap<String, ActiveLease>,
    /// Agents' leases waiting for a person to finish. One exists only while a
    /// person drives that machine, and becomes its driver again when they stop.
    pub(super) parked: BTreeMap<String, ActiveLease>,
    pub(super) watchers: BTreeMap<String, Vec<ActiveLease>>,
    pub(super) by_id: HashMap<LeaseId, LeaseLocator>,
    /// Number of in-flight backend operations currently executing on each
    /// lease. Leases with `in_flight > 0` are never expired by pruning.
    in_flight: HashMap<LeaseId, usize>,
    /// Number of in-flight backend operations per machine (used to defer disk
    /// deletion while a guest `Exec` is still running).
    in_flight_by_machine: HashMap<String, usize>,
    /// Machines whose exclusive operation gate is currently held. Coordinated
    /// via `BrokerEngine::notify` so ownership calls support bounded waits.
    pub(super) busy_machines: BTreeSet<String>,
    /// Recently preempted lease IDs with reason, so displaced agents receive a
    /// typed `Preempted` refusal instead of a generic expiry error.
    preempted: VecDeque<(LeaseId, String)>,
    /// Destination names currently being cloned or forked so no other client
    /// can claim or overwrite them before the creator's lease is installed.
    pub(super) pending_clones: BTreeSet<String>,
    /// Machines currently starting so concurrent starts never oversubscribe
    /// host VM capacity.
    pub(super) starting_machines: BTreeSet<String>,
    /// Disposable machines awaiting stop + disk deletion. Kept blocked from
    /// new claims/take_over/watch until deletion succeeds.
    pub(super) pending_deletes: BTreeSet<String>,
    /// Subset of `pending_deletes` currently being deleted by a worker so two
    /// workers never race to delete the same clone simultaneously.
    pub(super) in_progress_deletes: BTreeSet<String>,
    /// Disposable machines that must be deleted when their lease ends.
    pub(super) disposable_machines: HashMap<String, Option<String>>,
    waiters: Vec<Waiter>,
    next_wait_seq: u64,
    /// Monotonically incremented on every human `EmergencyDisconnect` so
    /// in-flight disk clones and forks started beforehand cannot install a new
    /// non-human lease after the kill switch completes.
    pub(super) disconnect_epoch: u64,
    pub(super) last_disconnect_reason: Option<String>,
    /// Machines agents started, which count against the slot kept for the
    /// person until they stop, whoever drives them by then.
    pub(super) started_by_agents: BTreeSet<String>,
    pub(super) settings: BrokerSettings,
    /// Why the saved settings could not be read.
    pub(super) settings_problem: Option<String>,
    pub(super) settings_path: Option<PathBuf>,
    pub(super) audit: AuditLog,
}

impl LeaseState {
    pub(super) fn is_reserved_or_deleting(&self, machine: &str) -> bool {
        self.pending_clones.contains(machine) || self.pending_deletes.contains(machine)
    }

    pub(super) fn has_machine_in_flight(&self, machine: &str) -> bool {
        self.in_flight_by_machine.get(machine).copied().unwrap_or(0) > 0
    }

    pub(super) fn begin_in_flight(&mut self, lease_id: &LeaseId, machine: &str) {
        *self.in_flight.entry(lease_id.clone()).or_insert(0) += 1;
        *self
            .in_flight_by_machine
            .entry(machine.to_owned())
            .or_insert(0) += 1;
    }

    pub(super) fn end_in_flight(&mut self, lease_id: &LeaseId, machine: &str, now: Instant) {
        if let Some(count) = self.in_flight.get_mut(lease_id) {
            *count = count.saturating_sub(1);
            if *count == 0 {
                self.in_flight.remove(lease_id);
            }
        }
        if let Some(count) = self.in_flight_by_machine.get_mut(machine) {
            *count = count.saturating_sub(1);
            if *count == 0 {
                self.in_flight_by_machine.remove(machine);
            }
        }
        // Extend the lease from operation completion so slow calls never leave
        // the lease immediately expired.
        if let Some(lease) = self.find_parked_mut(lease_id) {
            lease.expires_at = lease.expires_at.max(now + lease.ttl);
        } else if let Ok(lease) = self.find_lease_mut(lease_id) {
            lease.expires_at = lease.expires_at.max(now + lease.ttl);
        }
    }

    fn is_in_flight(&self, lease_id: &LeaseId) -> bool {
        self.in_flight.get(lease_id).copied().unwrap_or(0) > 0
    }

    /// Expires idle leases whose deadlines have passed and enqueues any expired
    /// disposable clones into `pending_deletes` (never discarding them).
    /// Returns true if any new pending deletes were queued.
    pub(super) fn prune_expired(&mut self, now: Instant) -> bool {
        let mut queued_delete = false;
        // Before the drivers, so a lapsed person never resumes an agent that
        // has left. Its clone stays: the person drives it, and their lease
        // deletes it when it ends.
        let expired_parked: Vec<String> = self
            .parked
            .iter()
            .filter(|(_, lease)| lease.expires_at <= now && !self.is_in_flight(&lease.id))
            .map(|(name, _)| name.clone())
            .collect();
        for name in expired_parked {
            if let Some(lease) = self.parked.remove(&name) {
                self.by_id.remove(&lease.id);
                self.audit.record(
                    "lease_expired",
                    Some(name),
                    Some(lease.owner),
                    "expired while waiting for a person",
                );
            }
        }
        let expired_drivers: Vec<String> = self
            .drivers
            .iter()
            .filter(|(_, lease)| lease.expires_at <= now && !self.is_in_flight(&lease.id))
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
                if !self.resume_parked(&name, now) && lease.disposable {
                    self.pending_deletes.insert(name);
                    queued_delete = true;
                }
            }
        }

        let watcher_machines: Vec<String> = self.watchers.keys().cloned().collect();
        for machine in watcher_machines {
            if let Some(list) = self.watchers.get_mut(&machine) {
                let mut kept = Vec::with_capacity(list.len());
                for lease in list.drain(..) {
                    let in_flight = self.in_flight.get(&lease.id).copied().unwrap_or(0) > 0;
                    if lease.expires_at <= now && !in_flight {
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
        queued_delete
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

    pub(super) fn find_parked_mut(&mut self, lease_id: &LeaseId) -> Option<&mut ActiveLease> {
        self.parked.values_mut().find(|lease| lease.id == *lease_id)
    }

    /// What the agent waiting for `machine` is told.
    pub(super) fn parked_reason(&self, machine: &str) -> String {
        let person = self
            .drivers
            .get(machine)
            .map_or("A person", |lease| lease.owner.label.as_str());
        format!("{person} is using {machine}; it is yours again when they hand it back")
    }

    /// Makes the agent waiting for `machine` its driver again, with a fresh
    /// lifetime. The caller has just removed the person's lease.
    pub(super) fn resume_parked(&mut self, machine: &str, now: Instant) -> bool {
        let Some(mut lease) = self.parked.remove(machine) else {
            return false;
        };
        lease.expires_at = now + lease.ttl;
        lease.paused_for_human = None;
        self.audit.record(
            "resumed",
            Some(machine.to_owned()),
            Some(lease.owner.clone()),
            "ok",
        );
        self.drivers.insert(machine.to_owned(), lease);
        true
    }

    /// Ends the lease waiting for `machine`, if any.
    pub(super) fn end_parked(&mut self, machine: &str, reason: &str) -> bool {
        let Some(lease) = self.parked.remove(machine) else {
            return false;
        };
        self.by_id.remove(&lease.id);
        self.record_preempted(lease.id, reason.to_owned());
        self.audit.record(
            "preempted",
            Some(machine.to_owned()),
            Some(lease.owner),
            reason,
        );
        true
    }

    /// Finds the machine a lease may act on. A refused call from a waiting
    /// agent shows it is still there, so it keeps its place.
    pub(super) fn lookup_machine(&mut self, lease_id: &LeaseId, now: Instant) -> Result<String> {
        if let Some(lease) = self.find_parked_mut(lease_id) {
            lease.expires_at = lease.expires_at.max(now + lease.ttl);
            let machine = lease.machine.clone();
            return Err(Error::Paused(self.parked_reason(&machine)));
        }
        if let Some(reason) = self.lookup_preempted(lease_id) {
            return Err(Error::Preempted(reason.to_owned()));
        }
        self.by_id
            .get(lease_id)
            .map(|locator| locator.machine.clone())
            .ok_or(Error::LeaseExpired)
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
        if self
            .parked
            .get(&locator.machine)
            .is_some_and(|lease| lease.id == *lease_id)
        {
            return Err(Error::Paused(self.parked_reason(&locator.machine)));
        }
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
            preempted: None,
        });
        Ok(seq)
    }

    pub(super) fn remove_waiter(&mut self, seq: u64) {
        self.waiters.retain(|waiter| waiter.seq != seq);
    }

    pub(super) fn waiter_preempted(&self, seq: u64) -> Option<&str> {
        self.waiters
            .iter()
            .find(|waiter| waiter.seq == seq)
            .and_then(|waiter| waiter.preempted.as_deref())
    }

    pub(super) fn preempt_waiters_below(&mut self, min_priority: u8, reason: &str) {
        for waiter in &mut self.waiters {
            if waiter.priority < min_priority && waiter.preempted.is_none() {
                waiter.preempted = Some(reason.to_owned());
            }
        }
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

    /// True if any waiter with priority `>= priority` is already queued for
    /// `target`, preventing zero-wait polling callers from jumping the queue.
    pub(super) fn has_waiter_with_at_least_priority(
        &self,
        priority: u8,
        target: &WaitTarget,
    ) -> bool {
        self.waiters
            .iter()
            .any(|waiter| waiter.target == *target && waiter.priority >= priority)
    }
}
