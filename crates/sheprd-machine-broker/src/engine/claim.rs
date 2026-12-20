//! Exclusive driver claiming for named machines and golden image clones,
//! with priority-ordered waiting and atomic clone-name reservation.

use super::{
    BrokerEngine, Clock, new_lease_id, parse_name, random_hex,
    state::{ActiveLease, LeaseLocator, LeaseState, MAX_DRIVER_LEASES, WaitTarget},
    validate_network_policy,
};
use crate::{Error, Result, backend::Backend};
use sheprd_machine_broker_client::protocol::{
    ClaimTarget, LeasePolicy, LeaseRole, NetworkPolicy, Owner, OwnerKind, Reply,
};
use sheprd_machine_host::Name;
use std::{
    collections::BTreeSet,
    time::{Duration, Instant},
};

/// RAII guard that guarantees a queued waiter is always removed on every exit
/// path (success, timeout, or early `?` error), so no orphaned waiter can ever
/// block subsequent claims.
struct WaiterGuard<'a, B: Backend> {
    engine: &'a BrokerEngine<B>,
    seq: u64,
}

impl<'a, B: Backend> WaiterGuard<'a, B> {
    fn enqueue(engine: &'a BrokerEngine<B>, priority: u8, target: WaitTarget) -> Result<Self> {
        let seq = engine.lock_state().enqueue_waiter(priority, target)?;
        Ok(Self { engine, seq })
    }

    fn seq(&self) -> u64 {
        self.seq
    }
}

impl<B: Backend> Drop for WaiterGuard<'_, B> {
    fn drop(&mut self) {
        self.engine.lock_state().remove_waiter(self.seq);
        self.engine.notify.notify_all();
    }
}

impl<B: Backend> BrokerEngine<B> {
    pub(super) fn claim(
        &self,
        target: ClaimTarget,
        owner: Owner,
        policy: LeasePolicy,
        clock: Clock,
    ) -> Result<Reply> {
        owner.validate()?;
        validate_network_policy(&policy.network)?;
        if !self.backend.supports_network_policy(&policy.network) {
            return Err(Error::Unsupported(format!(
                "backend does not enforce requested network policy {:?}",
                policy.network
            )));
        }
        let ttl = Duration::from_secs(policy.clamped_ttl());
        let wait = Duration::from_secs(policy.clamped_wait());
        match target {
            ClaimTarget::Machine { name } => {
                self.claim_machine(&name, owner, policy.network, ttl, wait, clock)
            }
            ClaimTarget::Image { image, name_prefix } => self.claim_image(
                &image,
                name_prefix.as_deref(),
                owner,
                policy.network,
                ttl,
                wait,
                policy.disposable,
                clock,
            ),
        }
    }

    fn claim_machine(
        &self,
        raw_name: &str,
        owner: Owner,
        network: NetworkPolicy,
        ttl: Duration,
        wait: Duration,
        clock: Clock,
    ) -> Result<Reply> {
        let name = parse_name(raw_name)?;
        let canonical = name.as_str().to_owned();
        if !self.machine_exists(&canonical)? {
            return Err(Error::NotFound(format!("machine {canonical}")));
        }

        let start = clock.now();
        let deadline = start + wait;
        let target = WaitTarget::Machine(canonical.clone());
        let waiter = if !wait.is_zero() {
            Some(WaiterGuard::enqueue(
                self,
                owner.kind.priority(),
                target.clone(),
            )?)
        } else {
            None
        };

        let mut queued_cleanup = false;
        let result = {
            let mut guard = self.lock_state();
            loop {
                let tick = if wait.is_zero() {
                    start
                } else {
                    Instant::now()
                };
                if guard.prune_expired(tick) {
                    queued_cleanup = true;
                }
                if let Some(waiter) = waiter.as_ref()
                    && let Some(reason) = guard.waiter_preempted(waiter.seq())
                {
                    break Err(Error::Preempted(reason.to_owned()));
                }
                if guard.pending_deletes.contains(&canonical) {
                    break Err(Error::NotFound(format!("machine {canonical}")));
                }
                if guard.pending_clones.contains(&canonical) {
                    break Err(Error::Busy(format!("{canonical} is being created")));
                }
                let is_free = !guard.drivers.contains_key(&canonical);
                let our_turn = match waiter.as_ref() {
                    Some(waiter) => guard.is_front_waiter(waiter.seq(), &target),
                    None => {
                        !guard.has_waiter_with_at_least_priority(owner.kind.priority(), &target)
                    }
                };
                if is_free && our_turn {
                    if guard.drivers.len() >= MAX_DRIVER_LEASES {
                        break Err(Error::Busy("too many active driver leases".into()));
                    }
                    let lease_id = match new_lease_id() {
                        Ok(id) => id,
                        Err(error) => break Err(error),
                    };
                    let disposable = guard.disposable_machines.contains_key(&canonical);
                    let source_image = guard
                        .disposable_machines
                        .get(&canonical)
                        .and_then(Clone::clone);
                    let lease = ActiveLease {
                        id: lease_id.clone(),
                        machine: canonical.clone(),
                        owner: owner.clone(),
                        role: LeaseRole::Driver,
                        disposable,
                        source_image,
                        network,
                        ttl,
                        expires_at: tick + ttl,
                        paused_for_human: None,
                    };
                    let info = lease.to_info(tick);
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
                        .record("claim", Some(canonical.clone()), Some(owner.clone()), "ok");
                    break Ok(Reply::Claimed { lease: info });
                }

                if wait.is_zero() || tick >= deadline {
                    let detail = guard
                        .drivers
                        .get(&canonical)
                        .map(|holder| {
                            format!(
                                "{canonical} is held by {} ({}s remaining)",
                                holder.owner.label,
                                holder.remaining_seconds(tick)
                            )
                        })
                        .unwrap_or_else(|| {
                            format!("{canonical} is busy (higher-priority waiter queued)")
                        });
                    break Err(Error::Busy(detail));
                }
                let remaining = deadline.saturating_duration_since(tick);
                let slice = remaining.min(Duration::from_millis(250));
                let (new_guard, _) = self
                    .notify
                    .wait_timeout(guard, slice)
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                guard = new_guard;
            }
        };

        drop(waiter);
        if queued_cleanup {
            let _ = self.drain_pending_deletes();
        }
        result
    }

    #[allow(clippy::too_many_arguments)]
    fn claim_image(
        &self,
        raw_image: &str,
        name_prefix: Option<&str>,
        owner: Owner,
        network: NetworkPolicy,
        ttl: Duration,
        wait: Duration,
        disposable: bool,
        clock: Clock,
    ) -> Result<Reply> {
        let image = parse_name(raw_image)?;
        // Validate prefix BEFORE enqueueing any waiter so invalid requests
        // never touch the wait queue.
        let prefix = match name_prefix {
            Some(raw) => parse_name(raw)?.as_str().to_owned(),
            None => image.as_str().to_owned(),
        };
        let images = self.backend.list_images()?;
        if !images.iter().any(|item| item.name == image.as_str()) {
            return Err(Error::NotFound(format!("image {}", image.as_str())));
        }

        let start = clock.now();
        let deadline = start + wait;
        let waiter = if !wait.is_zero() {
            Some(WaiterGuard::enqueue(
                self,
                owner.kind.priority(),
                WaitTarget::Capacity,
            )?)
        } else {
            None
        };

        let reserved_clone = loop {
            let tick = if wait.is_zero() {
                start
            } else {
                Instant::now()
            };
            let existing: BTreeSet<String> = self
                .backend
                .list_machines()?
                .into_iter()
                .map(|item| item.name)
                .collect();
            let _cap_guard = self.lock_capacity();
            let cap = self.backend.capacity()?;
            let mut guard = self.lock_state();
            if let Some(waiter) = waiter.as_ref()
                && let Some(reason) = guard.waiter_preempted(waiter.seq())
            {
                break Err(Error::Preempted(reason.to_owned()));
            }
            let our_turn = match waiter.as_ref() {
                Some(waiter) => guard.is_front_waiter(waiter.seq(), &WaitTarget::Capacity),
                None => !guard.has_waiter_with_at_least_priority(
                    owner.kind.priority(),
                    &WaitTarget::Capacity,
                ),
            };
            let pending = u32::try_from(
                guard
                    .pending_clones
                    .len()
                    .saturating_add(guard.starting_machines.len()),
            )
            .unwrap_or(u32::MAX);
            if cap.available > pending && our_turn {
                let epoch = guard.disconnect_epoch;
                break reserve_clone_name_locked(&prefix, &existing, &mut guard)
                    .map(|name| (name, epoch));
            }
            if wait.is_zero() || tick >= deadline {
                break Err(Error::CapacityFull(format!(
                    "all {} VM slots are in use ({} managed, {} external)",
                    cap.limit, cap.in_use, cap.other_vms
                )));
            }
            drop(_cap_guard);
            let remaining = deadline.saturating_duration_since(tick);
            let slice = remaining.min(Duration::from_millis(250));
            let (_guard, _) = self
                .notify
                .wait_timeout(guard, slice)
                .unwrap_or_else(std::sync::PoisonError::into_inner);
        };

        drop(waiter);
        let (clone_name, start_epoch) = reserved_clone?;
        let clone_str = clone_name.as_str().to_owned();

        if let Err(error) = self.backend.create_from_image(&clone_name, &image) {
            self.lock_state().pending_clones.remove(&clone_str);
            self.notify.notify_all();
            return Err(error);
        }

        let lease_id = match new_lease_id() {
            Ok(id) => id,
            Err(error) => {
                let _ = self.backend.delete_machine(&clone_name);
                self.lock_state().pending_clones.remove(&clone_str);
                self.notify.notify_all();
                return Err(error);
            }
        };

        // Start the lease TTL after disk cloning completes.
        let grant_now = clock.now();
        let mut guard = self.lock_state();
        guard.pending_clones.remove(&clone_str);
        if owner.kind != OwnerKind::Human && guard.disconnect_epoch != start_epoch {
            let reason = guard
                .last_disconnect_reason
                .clone()
                .unwrap_or_else(|| "emergency disconnect".to_owned());
            guard.pending_deletes.insert(clone_str);
            drop(guard);
            self.drain_pending_deletes();
            self.notify.notify_all();
            return Err(Error::Preempted(reason));
        }
        if guard.drivers.len() >= MAX_DRIVER_LEASES {
            drop(guard);
            let _ = self.backend.delete_machine(&clone_name);
            self.notify.notify_all();
            return Err(Error::Busy("too many active driver leases".into()));
        }

        let source_image = Some(image.as_str().to_owned());
        if disposable {
            guard
                .disposable_machines
                .insert(clone_str.clone(), source_image.clone());
        }
        let lease = ActiveLease {
            id: lease_id.clone(),
            machine: clone_str.clone(),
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
                machine: clone_str.clone(),
                role: LeaseRole::Driver,
            },
        );
        guard.drivers.insert(clone_str.clone(), lease);
        guard.audit.record(
            "claim_image",
            Some(clone_str),
            Some(owner),
            format!("cloned from {}", image.as_str()),
        );
        Ok(Reply::Claimed { lease: info })
    }
}

fn reserve_clone_name_locked(
    prefix: &str,
    existing: &BTreeSet<String>,
    guard: &mut LeaseState,
) -> Result<Name> {
    let stem_len = prefix.len().min(55);
    let stem = &prefix[..stem_len];
    for _ in 0..32 {
        let candidate = format!("{stem}-{}", random_hex(4)?);
        if !existing.contains(&candidate)
            && !guard.is_reserved_or_deleting(&candidate)
            && !guard.drivers.contains_key(&candidate)
            && let Ok(name) = Name::try_from(candidate.clone())
        {
            guard.pending_clones.insert(candidate);
            return Ok(name);
        }
    }
    Err(Error::Busy("unable to allocate unique clone name".into()))
}
