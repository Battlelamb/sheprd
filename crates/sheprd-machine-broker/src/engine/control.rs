//! Who drives a machine: renewing and ending leases, and a person taking a
//! machine over and handing it back.

use super::{
    BrokerEngine, Clock, OWNERSHIP_WAIT_TIMEOUT, new_lease_id, parse_name,
    state::{ActiveLease, LeaseLocator},
};
use crate::{Error, Result, backend::Backend};
use sheprd_machine_broker_client::protocol::{
    LeaseId, LeasePolicy, LeaseRole, MAX_REASON_BYTES, NetworkPolicy, Owner, OwnerKind, Reply,
    clamp_ttl,
};
use std::time::{Duration, Instant};

/// What a take over leaves standing.
#[derive(Clone, Copy, Debug)]
pub(super) struct Keep {
    /// Make a temporary clone permanent.
    pub(super) machine: bool,
    /// Let the agent wait for the machine rather than lose it.
    pub(super) driver: bool,
}

impl<B: Backend> BrokerEngine<B> {
    pub(super) fn renew(
        &self,
        lease_id: &LeaseId,
        ttl_seconds: Option<u64>,
        now: Instant,
    ) -> Result<Reply> {
        let mut guard = self.lock_state();
        let agents = guard.ttl_for(OwnerKind::Agent, Duration::MAX);
        let longest = |kind| match kind {
            OwnerKind::Human => Duration::MAX,
            OwnerKind::Agent | OwnerKind::Automation => agents,
        };
        // An agent waiting for a person keeps its place by renewing, and
        // learns from the reply that it is still waiting.
        let waiting = guard
            .find_parked_mut(lease_id)
            .map(|lease| lease.machine.clone())
            .map(|machine| guard.parked_reason(&machine));
        let lease = if waiting.is_some() {
            guard.find_parked_mut(lease_id).ok_or(Error::LeaseExpired)?
        } else {
            guard.find_lease_mut(lease_id)?
        };
        let ttl = ttl_seconds
            .map(|seconds| Duration::from_secs(clamp_ttl(seconds)))
            .unwrap_or(lease.ttl)
            .min(longest(lease.owner.kind));
        lease.ttl = ttl;
        lease.expires_at = now + ttl;
        let mut info = lease.to_info(now);
        if waiting.is_some() {
            info.paused_for_human = waiting;
        }
        let machine = info.machine.clone();
        let owner = info.owner.clone();
        guard
            .audit
            .record("renew", Some(machine), Some(owner), "ok");
        Ok(Reply::Renewed { lease: info })
    }

    pub(super) fn release(&self, lease_id: &LeaseId, clock: Clock) -> Result<Reply> {
        let target_machine = {
            let mut guard = self.lock_state();
            match guard.find_parked_mut(lease_id) {
                Some(lease) => lease.machine.clone(),
                None => guard.lookup_machine(lease_id, clock.now())?,
            }
        };
        let (machine, owner, delete_clone) = {
            let _gate = self.acquire_machine_gate(&target_machine, Some(OWNERSHIP_WAIT_TIMEOUT))?;
            let mut guard = self.lock_state();
            if let Some(reason) = guard.lookup_preempted(lease_id) {
                return Err(Error::Preempted(reason.to_owned()));
            }
            let locator = guard.by_id.remove(lease_id).ok_or(Error::LeaseExpired)?;
            if guard.find_parked_mut(lease_id).is_some()
                && let Some(lease) = guard.parked.remove(&locator.machine)
            {
                // The agent leaves while a person drives; the machine is theirs.
                guard.audit.record(
                    "release",
                    Some(locator.machine.clone()),
                    Some(lease.owner),
                    "left while waiting for a person",
                );
                return Ok(Reply::Released {
                    machine: locator.machine,
                    deleted: false,
                });
            }
            match locator.role {
                LeaseRole::Driver => {
                    let lease = guard
                        .drivers
                        .remove(&locator.machine)
                        .ok_or(Error::LeaseExpired)?;
                    // An agent waiting for the machine gets it back, clone and all.
                    let delete = lease.disposable && !guard.parked.contains_key(&locator.machine);
                    if delete {
                        // Reserve in `pending_deletes` BEFORE releasing the lock so
                        // no other client can claim this clone while cleanup runs.
                        guard.pending_deletes.insert(locator.machine.clone());
                    }
                    guard.audit.record(
                        "release",
                        Some(locator.machine.clone()),
                        Some(lease.owner.clone()),
                        if delete {
                            "released_and_deleting"
                        } else {
                            "ok"
                        },
                    );
                    guard.resume_parked(&locator.machine, clock.now());
                    (locator.machine, lease.owner, delete)
                }
                LeaseRole::Watcher => {
                    let mut owner = None;
                    if let Some(list) = guard.watchers.get_mut(&locator.machine) {
                        if let Some(pos) = list.iter().position(|item| item.id == *lease_id) {
                            owner = Some(list.remove(pos).owner);
                        }
                        if list.is_empty() {
                            guard.watchers.remove(&locator.machine);
                        }
                    }
                    let owner = owner.ok_or(Error::LeaseExpired)?;
                    guard.audit.record(
                        "unwatch",
                        Some(locator.machine.clone()),
                        Some(owner.clone()),
                        "ok",
                    );
                    (locator.machine, owner, false)
                }
            }
        };

        let mut deleted = false;
        if delete_clone {
            deleted = self.delete_pending_clone(&machine, Some(owner))?;
        }
        self.notify.notify_all();
        Ok(Reply::Released { machine, deleted })
    }

    pub(super) fn take_over(
        &self,
        raw_machine: &str,
        owner: Owner,
        ttl_seconds: Option<u64>,
        keep: Keep,
        clock: Clock,
    ) -> Result<Reply> {
        owner.validate()?;
        if owner.kind != OwnerKind::Human {
            return Err(Error::Unauthorized(
                "only human callers may take_over a machine".into(),
            ));
        }
        let name = parse_name(raw_machine)?;
        let canonical = name.as_str().to_owned();
        if !self.machine_exists(&canonical)? {
            return Err(Error::NotFound(format!("machine {canonical}")));
        }

        let _gate = self.acquire_machine_gate(&canonical, Some(OWNERSHIP_WAIT_TIMEOUT))?;
        // Sample time AFTER acquiring the gate so waiting never consumes the
        // new lease's lifetime.
        let grant_now = clock.now();
        let ttl = Duration::from_secs(
            ttl_seconds
                .map(clamp_ttl)
                .unwrap_or_else(|| LeasePolicy::default().clamped_ttl()),
        );
        let lease_id = new_lease_id()?;
        let mut guard = self.lock_state();
        if guard.pending_deletes.contains(&canonical) {
            return Err(Error::NotFound(format!("machine {canonical}")));
        }
        if guard.pending_clones.contains(&canonical) {
            return Err(Error::Busy(format!("{canonical} is being created")));
        }

        let (prev_disposable, prev_source_image, network) =
            if let Some(mut previous) = guard.drivers.remove(&canonical) {
                let kept = (
                    previous.disposable,
                    previous.source_image.clone(),
                    previous.network.clone(),
                );
                let reason = format!("taken over by {}", owner.label);
                // Agents wait for people; people do not wait for each other.
                // An agent already waiting stays when one person follows another.
                if keep.driver && previous.owner.kind != OwnerKind::Human {
                    previous.expires_at = previous.expires_at.max(grant_now + previous.ttl);
                    guard.audit.record(
                        "parked",
                        Some(canonical.clone()),
                        Some(previous.owner.clone()),
                        &reason,
                    );
                    guard.parked.insert(canonical.clone(), previous);
                } else {
                    guard.by_id.remove(&previous.id);
                    guard.record_preempted(previous.id, reason.clone());
                    guard.audit.record(
                        "preempted",
                        Some(canonical.clone()),
                        Some(previous.owner),
                        format!("preempted by {}", owner.label),
                    );
                }
                if !keep.driver {
                    guard.end_parked(&canonical, &reason);
                }
                kept
            } else {
                let disposable = guard.disposable_machines.contains_key(&canonical);
                let source_image = guard
                    .disposable_machines
                    .get(&canonical)
                    .and_then(Clone::clone);
                (disposable, source_image, NetworkPolicy::HostNat)
            };

        // When the human caller explicitly preserves the machine (for example
        // Sheprd.app interacting with, suspending, or deleting a VM), promote
        // any disposable clone to persistent so lease expiry or release can
        // never delete its disk or saved state behind the user's back.
        let (disposable, source_image, outcome) = if keep.machine && prev_disposable {
            guard.disposable_machines.remove(&canonical);
            (false, None, "ok (preserved)")
        } else if keep.machine {
            guard.disposable_machines.remove(&canonical);
            (false, prev_source_image, "ok")
        } else {
            (prev_disposable, prev_source_image, "ok")
        };

        if keep.machine
            && let Some(waiting) = guard.parked.get_mut(&canonical)
        {
            waiting.disposable = false;
        }

        let lease = ActiveLease {
            id: lease_id.clone(),
            machine: canonical.clone(),
            owner: owner.clone(),
            role: LeaseRole::Driver,
            disposable,
            source_image,
            network,
            ttl,
            expires_at: grant_now + ttl,
            paused_for_human: None,
        };
        let info = lease.to_info(grant_now);
        guard.by_id.insert(
            lease_id,
            LeaseLocator {
                machine: canonical.clone(),
                role: LeaseRole::Driver,
            },
        );
        guard.drivers.insert(canonical.clone(), lease);
        guard
            .audit
            .record("take_over", Some(canonical), Some(owner), outcome);
        self.notify.notify_all();
        Ok(Reply::Claimed { lease: info })
    }

    pub(super) fn hand_back(&self, lease_id: &LeaseId, clock: Clock) -> Result<Reply> {
        let machine = self.lock_state().lookup_machine(lease_id, clock.now())?;
        let _gate = self.acquire_machine_gate(&machine, Some(OWNERSHIP_WAIT_TIMEOUT))?;
        let mut guard = self.lock_state();
        let lease = guard.find_lease_mut(lease_id)?;
        if lease.role != LeaseRole::Driver {
            return Err(Error::Unauthorized(
                "only the active driver may hand a machine back".into(),
            ));
        }
        let person = lease.owner.clone();
        let Some(agent) = guard.parked.get(&machine).map(|lease| lease.owner.clone()) else {
            return Err(Error::NotFound(format!("an agent waiting for {machine}")));
        };
        guard.by_id.remove(lease_id);
        guard.drivers.remove(&machine);
        guard.audit.record(
            "hand_back",
            Some(machine.clone()),
            Some(person),
            format!("handed back to {}", agent.label),
        );
        guard.resume_parked(&machine, clock.now());
        drop(guard);
        self.notify.notify_all();
        Ok(Reply::HandedBack {
            machine,
            owner: agent,
        })
    }

    pub(super) fn pause_for_human(
        &self,
        lease_id: &LeaseId,
        reason: String,
        now: Instant,
    ) -> Result<Reply> {
        let trimmed = reason.trim();
        if trimmed.is_empty()
            || reason.len() > MAX_REASON_BYTES
            || reason.chars().any(char::is_control)
        {
            return Err(Error::InvalidRequest(
                "pause_for_human reason must be 1..=512 printable characters".into(),
            ));
        }
        let mut guard = self.lock_state();
        let lease = guard.find_lease_mut(lease_id)?;
        if lease.role != LeaseRole::Driver {
            return Err(Error::Unauthorized(
                "only the active driver may call pause_for_human".into(),
            ));
        }
        lease.paused_for_human = Some(trimmed.to_owned());
        lease.expires_at = now + lease.ttl;
        let info = lease.to_info(now);
        let machine = info.machine.clone();
        let owner = info.owner.clone();
        guard
            .audit
            .record("pause_for_human", Some(machine), Some(owner), trimmed);
        Ok(Reply::PausedForHuman { lease: info })
    }

    pub(super) fn handoff(
        &self,
        lease_id: &LeaseId,
        to: Owner,
        ttl_seconds: Option<u64>,
        clock: Clock,
    ) -> Result<Reply> {
        to.validate()?;
        let machine = self.lock_state().lookup_machine(lease_id, clock.now())?;
        let _gate = self.acquire_machine_gate(&machine, Some(OWNERSHIP_WAIT_TIMEOUT))?;
        let grant_now = clock.now();
        let new_id = new_lease_id()?;
        let mut guard = self.lock_state();
        if let Some(reason) = guard.lookup_preempted(lease_id) {
            return Err(Error::Preempted(reason.to_owned()));
        }
        let locator = guard
            .by_id
            .get(lease_id)
            .cloned()
            .ok_or(Error::LeaseExpired)?;
        if locator.role != LeaseRole::Driver {
            return Err(Error::Unauthorized(
                "only a driver lease can be handed off".into(),
            ));
        }
        let old = guard
            .drivers
            .remove(&locator.machine)
            .ok_or(Error::LeaseExpired)?;
        guard.by_id.remove(lease_id);
        if to.kind != OwnerKind::Human {
            // The person gave the machine to another agent instead.
            guard.end_parked(&locator.machine, &format!("handed off to {}", to.label));
        }

        let ttl = ttl_seconds
            .map(|seconds| Duration::from_secs(clamp_ttl(seconds)))
            .unwrap_or(old.ttl);
        let ttl = guard.ttl_for(to.kind, ttl);
        let new_lease = ActiveLease {
            id: new_id.clone(),
            machine: old.machine.clone(),
            owner: to.clone(),
            role: LeaseRole::Driver,
            disposable: old.disposable,
            source_image: old.source_image,
            network: old.network,
            ttl,
            expires_at: grant_now + ttl,
            paused_for_human: None,
        };
        let info = new_lease.to_info(grant_now);
        guard.by_id.insert(
            new_id,
            LeaseLocator {
                machine: old.machine.clone(),
                role: LeaseRole::Driver,
            },
        );
        guard.drivers.insert(old.machine.clone(), new_lease);
        guard.audit.record(
            "handoff",
            Some(old.machine),
            Some(old.owner),
            format!("handed off to {}", to.label),
        );
        guard
            .audit
            .record("received", Some(machine), Some(to), "ok");
        Ok(Reply::Claimed { lease: info })
    }
}
