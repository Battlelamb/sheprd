//! Core broker engine: exclusive driver leases, priority wait queue, human
//! preemption, read-only watchers, disposable image clones, and audit log.

mod ops;
mod state;

use crate::{
    Error, Result,
    backend::{Backend, BackendMachine},
};
use sheprd_machine_broker_client::protocol::{
    ClaimTarget, LeaseId, LeasePolicy, LeaseRole, MAX_ALLOWLIST_DOMAINS, MAX_REASON_BYTES,
    MachineInfo, NetworkPolicy, Owner, OwnerKind, PROTOCOL_VERSION, Reply, Request, clamp_ttl,
};
use sheprd_machine_host::Name;
use state::{
    ActiveLease, LeaseLocator, LeaseState, MAX_DRIVER_LEASES, MAX_WATCHERS_PER_MACHINE, WaitTarget,
};
use std::{
    collections::BTreeSet,
    sync::{Condvar, Mutex},
    time::{Duration, Instant},
};

/// Shared broker coordinator parameterized over a [`Backend`].
pub struct BrokerEngine<B: Backend> {
    backend: B,
    boot_id: String,
    state: Mutex<LeaseState>,
    notify: Condvar,
}

impl<B: Backend> BrokerEngine<B> {
    pub fn new(backend: B) -> Self {
        Self {
            backend,
            boot_id: random_hex(8),
            state: Mutex::new(LeaseState::default()),
            notify: Condvar::new(),
        }
    }

    pub fn backend(&self) -> &B {
        &self.backend
    }

    pub fn boot_id(&self) -> &str {
        &self.boot_id
    }

    /// Dispatches one wire [`Request`] using the wall clock (`Instant::now()`).
    pub fn handle(&self, request: Request) -> Result<Reply> {
        self.handle_at(request, Instant::now())
    }

    /// Dispatches one wire [`Request`] against an explicit `now` timestamp
    /// (used directly in deterministic unit tests).
    pub fn handle_at(&self, request: Request, now: Instant) -> Result<Reply> {
        self.reap_expired(now);
        match request {
            Request::Hello { client } => {
                client.validate()?;
                self.lock_state()
                    .audit
                    .record("hello", None, Some(client), "ok");
                Ok(Reply::Hello {
                    protocol: PROTOCOL_VERSION,
                    broker_version: env!("CARGO_PKG_VERSION").to_owned(),
                    boot_id: self.boot_id.clone(),
                })
            }
            Request::Status => {
                let machines = self.build_machine_list(now)?;
                let images = self.backend.list_images()?;
                let capacity = self.backend.capacity()?;
                Ok(Reply::Status {
                    machines,
                    images,
                    capacity,
                })
            }
            Request::ListMachines => Ok(Reply::Machines {
                machines: self.build_machine_list(now)?,
            }),
            Request::ListImages => Ok(Reply::Images {
                images: self.backend.list_images()?,
            }),
            Request::Capacity => Ok(Reply::Capacity {
                capacity: self.backend.capacity()?,
            }),
            Request::Claim {
                target,
                owner,
                policy,
            } => self.claim(target, owner, policy, now),
            Request::Renew {
                lease_id,
                ttl_seconds,
            } => self.renew(&lease_id, ttl_seconds, now),
            Request::Release { lease_id } => self.release(&lease_id, now),
            Request::TakeOver {
                machine,
                owner,
                ttl_seconds,
            } => self.take_over(&machine, owner, ttl_seconds, now),
            Request::PauseForHuman { lease_id, reason } => {
                self.pause_for_human(&lease_id, reason, now)
            }
            Request::Handoff {
                lease_id,
                to,
                ttl_seconds,
            } => self.handoff(&lease_id, to, ttl_seconds, now),
            Request::Watch {
                machine,
                owner,
                ttl_seconds,
            } => self.watch(&machine, owner, ttl_seconds, now),
            Request::Start { lease_id } => self.start_machine(&lease_id, now),
            Request::Suspend { lease_id } => self.suspend_machine(&lease_id, now),
            Request::Stop { lease_id, force } => self.stop_machine(&lease_id, force, now),
            Request::Snapshot { lease_id, image } => self.snapshot(&lease_id, &image, now),
            Request::Fork {
                lease_id,
                name,
                owner,
                ttl_seconds,
            } => self.fork(&lease_id, &name, owner, ttl_seconds, now),
            Request::Agent { lease_id, request } => self.agent(&lease_id, request, now),
            Request::Audit { since, limit } => {
                let entries = self.lock_state().audit.list(since, limit);
                Ok(Reply::Audit { entries })
            }
        }
    }

    /// Expires stale leases and deletes any expired disposable clones outside
    /// the lease mutex. Returns the names of deleted disposable clones.
    pub fn reap_expired(&self, now: Instant) -> Vec<String> {
        let expired = self.lock_state().prune_expired(now);
        if expired.is_empty() {
            return Vec::new();
        }
        let mut deleted = Vec::new();
        for name in expired {
            if let Ok(parsed) = Name::try_from(name.clone()) {
                let _ = self.backend.stop(&parsed, true);
                match self.backend.delete_machine(&parsed) {
                    Ok(()) => {
                        self.lock_state().audit.record(
                            "disposable_delete",
                            Some(name.clone()),
                            None,
                            "ok",
                        );
                        deleted.push(name);
                    }
                    Err(error) => {
                        tracing::warn!(machine = %name, %error, "Failed to delete expired clone");
                    }
                }
            }
        }
        self.notify.notify_all();
        deleted
    }

    fn lock_state(&self) -> std::sync::MutexGuard<'_, LeaseState> {
        self.state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    fn build_machine_list(&self, now: Instant) -> Result<Vec<MachineInfo>> {
        let raw = self.backend.list_machines()?;
        let state = self.lock_state();
        Ok(raw
            .into_iter()
            .map(|item| Self::decorate_machine(item, &state, now))
            .collect())
    }

    fn decorate_machine(item: BackendMachine, state: &LeaseState, now: Instant) -> MachineInfo {
        let driver = state
            .drivers
            .get(&item.name)
            .filter(|lease| lease.expires_at > now)
            .map(|lease| lease.to_summary(now));
        let watchers = state
            .watchers
            .get(&item.name)
            .map(|list| {
                u32::try_from(list.iter().filter(|lease| lease.expires_at > now).count())
                    .unwrap_or(u32::MAX)
            })
            .unwrap_or(0);
        let disposable = state.disposable_machines.contains_key(&item.name);
        let source_image = state
            .disposable_machines
            .get(&item.name)
            .and_then(Clone::clone);
        MachineInfo {
            name: item.name,
            guest_os: item.guest_os,
            state: item.state,
            saved: item.saved,
            ready: item.ready,
            disk_bytes: item.disk_bytes,
            driver,
            watchers,
            disposable,
            source_image,
        }
    }

    fn claim(
        &self,
        target: ClaimTarget,
        owner: Owner,
        policy: LeasePolicy,
        now: Instant,
    ) -> Result<Reply> {
        owner.validate()?;
        validate_network_policy(&policy.network)?;
        let ttl = Duration::from_secs(policy.clamped_ttl());
        let wait = Duration::from_secs(policy.clamped_wait());
        match target {
            ClaimTarget::Machine { name } => self.claim_machine(&name, owner, ttl, wait, now),
            ClaimTarget::Image { image, name_prefix } => self.claim_image(
                &image,
                name_prefix.as_deref(),
                owner,
                ttl,
                wait,
                policy.disposable,
                now,
            ),
        }
    }

    fn claim_machine(
        &self,
        raw_name: &str,
        owner: Owner,
        ttl: Duration,
        wait: Duration,
        now: Instant,
    ) -> Result<Reply> {
        let name = parse_name(raw_name)?;
        let canonical = name.as_str().to_owned();
        if !self.machine_exists(&canonical)? {
            return Err(Error::NotFound(format!("machine {canonical}")));
        }

        let deadline = now + wait;
        let target = WaitTarget::Machine(canonical.clone());
        let mut guard = self.lock_state();
        let waiter_seq = if !wait.is_zero() {
            Some(guard.enqueue_waiter(owner.kind.priority(), target.clone())?)
        } else {
            None
        };

        let result = loop {
            let tick = if wait.is_zero() { now } else { Instant::now() };
            let _ = guard.prune_expired(tick);
            let is_free = !guard.drivers.contains_key(&canonical);
            let our_turn = waiter_seq
                .map(|seq| guard.is_front_waiter(seq, &target))
                .unwrap_or(true);
            if is_free && our_turn {
                if guard.drivers.len() >= MAX_DRIVER_LEASES {
                    break Err(Error::Busy("too many active driver leases".into()));
                }
                let lease_id = new_lease_id();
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
                    .unwrap_or_else(|| format!("{canonical} is busy"));
                break Err(Error::Busy(detail));
            }
            let remaining = deadline.saturating_duration_since(tick);
            let slice = remaining.min(Duration::from_millis(250));
            let (new_guard, _) = self
                .notify
                .wait_timeout(guard, slice)
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            guard = new_guard;
        };

        if let Some(seq) = waiter_seq {
            guard.remove_waiter(seq);
            self.notify.notify_all();
        }
        result
    }

    #[allow(clippy::too_many_arguments)]
    fn claim_image(
        &self,
        raw_image: &str,
        name_prefix: Option<&str>,
        owner: Owner,
        ttl: Duration,
        wait: Duration,
        disposable: bool,
        now: Instant,
    ) -> Result<Reply> {
        let image = parse_name(raw_image)?;
        let images = self.backend.list_images()?;
        if !images.iter().any(|item| item.name == image.as_str()) {
            return Err(Error::NotFound(format!("image {}", image.as_str())));
        }

        let deadline = now + wait;
        let waiter_seq = if !wait.is_zero() {
            Some(
                self.lock_state()
                    .enqueue_waiter(owner.kind.priority(), WaitTarget::Capacity)?,
            )
        } else {
            None
        };

        let capacity_ok = loop {
            let tick = if wait.is_zero() { now } else { Instant::now() };
            let cap = self.backend.capacity()?;
            let guard = self.lock_state();
            let our_turn = waiter_seq
                .map(|seq| guard.is_front_waiter(seq, &WaitTarget::Capacity))
                .unwrap_or(true);
            let pending = u32::try_from(guard.pending_clones.len()).unwrap_or(u32::MAX);
            if cap.available > pending && our_turn {
                break Ok(());
            }
            if wait.is_zero() || tick >= deadline {
                break Err(Error::CapacityFull(format!(
                    "all {} VM slots are in use ({} managed, {} external)",
                    cap.limit, cap.in_use, cap.other_vms
                )));
            }
            let remaining = deadline.saturating_duration_since(tick);
            let slice = remaining.min(Duration::from_millis(250));
            let (_guard, _) = self
                .notify
                .wait_timeout(guard, slice)
                .unwrap_or_else(std::sync::PoisonError::into_inner);
        };

        if let Some(seq) = waiter_seq {
            self.lock_state().remove_waiter(seq);
            self.notify.notify_all();
        }
        capacity_ok?;

        let prefix = match name_prefix {
            Some(raw) => parse_name(raw)?.as_str().to_owned(),
            None => image.as_str().to_owned(),
        };
        let clone_name = self.reserve_clone_name(&prefix)?;

        if let Err(error) = self.backend.create_from_image(&clone_name, &image) {
            self.lock_state().pending_clones.remove(clone_name.as_str());
            self.notify.notify_all();
            return Err(error);
        }

        let clone_str = clone_name.as_str().to_owned();
        let grant_now = if wait.is_zero() { now } else { Instant::now() };
        let mut guard = self.lock_state();
        guard.pending_clones.remove(&clone_str);
        if guard.drivers.len() >= MAX_DRIVER_LEASES {
            drop(guard);
            let _ = self.backend.delete_machine(&clone_name);
            return Err(Error::Busy("too many active driver leases".into()));
        }

        let lease_id = new_lease_id();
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

    fn reserve_clone_name(&self, prefix: &str) -> Result<Name> {
        let existing: BTreeSet<String> = self
            .backend
            .list_machines()?
            .into_iter()
            .map(|item| item.name)
            .collect();
        let mut guard = self.lock_state();
        let stem_len = prefix.len().min(55);
        let stem = &prefix[..stem_len];
        for _ in 0..32 {
            let candidate = format!("{stem}-{}", random_hex(4));
            if !existing.contains(&candidate)
                && !guard.pending_clones.contains(&candidate)
                && !guard.drivers.contains_key(&candidate)
                && let Ok(name) = Name::try_from(candidate.clone())
            {
                guard.pending_clones.insert(candidate);
                return Ok(name);
            }
        }
        Err(Error::Busy("unable to allocate unique clone name".into()))
    }

    fn renew(&self, lease_id: &LeaseId, ttl_seconds: Option<u64>, now: Instant) -> Result<Reply> {
        let mut guard = self.lock_state();
        let lease = guard.find_lease_mut(lease_id)?;
        let ttl = ttl_seconds
            .map(|seconds| Duration::from_secs(clamp_ttl(seconds)))
            .unwrap_or(lease.ttl);
        lease.ttl = ttl;
        lease.expires_at = now + ttl;
        let info = lease.to_info(now);
        let machine = info.machine.clone();
        let owner = info.owner.clone();
        guard
            .audit
            .record("renew", Some(machine), Some(owner), "ok");
        Ok(Reply::Renewed { lease: info })
    }

    fn release(&self, lease_id: &LeaseId, _now: Instant) -> Result<Reply> {
        let (machine, owner, delete_clone) = {
            let mut guard = self.lock_state();
            if let Some(reason) = guard.lookup_preempted(lease_id) {
                return Err(Error::Preempted(reason.to_owned()));
            }
            let locator = guard.by_id.remove(lease_id).ok_or(Error::LeaseExpired)?;
            match locator.role {
                LeaseRole::Driver => {
                    let lease = guard
                        .drivers
                        .remove(&locator.machine)
                        .ok_or(Error::LeaseExpired)?;
                    let delete = lease.disposable;
                    if delete {
                        guard.disposable_machines.remove(&locator.machine);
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
            let parsed = parse_name(&machine)?;
            let _ = self.backend.stop(&parsed, true);
            self.backend.delete_machine(&parsed)?;
            deleted = true;
            self.lock_state().audit.record(
                "disposable_delete",
                Some(machine.clone()),
                Some(owner),
                "ok",
            );
        }
        self.notify.notify_all();
        Ok(Reply::Released { machine, deleted })
    }

    fn take_over(
        &self,
        raw_machine: &str,
        owner: Owner,
        ttl_seconds: Option<u64>,
        now: Instant,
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

        let ttl = Duration::from_secs(
            ttl_seconds
                .map(clamp_ttl)
                .unwrap_or_else(|| LeasePolicy::default().clamped_ttl()),
        );
        let mut guard = self.lock_state();
        let (disposable, source_image) = if let Some(previous) = guard.drivers.remove(&canonical) {
            guard.by_id.remove(&previous.id);
            let reason = format!("taken over by {}", owner.label);
            guard.record_preempted(previous.id, reason);
            guard.audit.record(
                "preempted",
                Some(canonical.clone()),
                Some(previous.owner),
                format!("preempted by {}", owner.label),
            );
            (previous.disposable, previous.source_image)
        } else {
            let disposable = guard.disposable_machines.contains_key(&canonical);
            let source_image = guard
                .disposable_machines
                .get(&canonical)
                .and_then(Clone::clone);
            (disposable, source_image)
        };

        let lease_id = new_lease_id();
        let lease = ActiveLease {
            id: lease_id.clone(),
            machine: canonical.clone(),
            owner: owner.clone(),
            role: LeaseRole::Driver,
            disposable,
            source_image,
            ttl,
            expires_at: now + ttl,
            paused_for_human: None,
        };
        let info = lease.to_info(now);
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
            .record("take_over", Some(canonical), Some(owner), "ok");
        self.notify.notify_all();
        Ok(Reply::Claimed { lease: info })
    }

    fn pause_for_human(&self, lease_id: &LeaseId, reason: String, now: Instant) -> Result<Reply> {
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

    fn handoff(
        &self,
        lease_id: &LeaseId,
        to: Owner,
        ttl_seconds: Option<u64>,
        now: Instant,
    ) -> Result<Reply> {
        to.validate()?;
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

        let ttl = ttl_seconds
            .map(|seconds| Duration::from_secs(clamp_ttl(seconds)))
            .unwrap_or(old.ttl);
        let new_id = new_lease_id();
        let new_lease = ActiveLease {
            id: new_id.clone(),
            machine: old.machine.clone(),
            owner: to.clone(),
            role: LeaseRole::Driver,
            disposable: old.disposable,
            source_image: old.source_image,
            ttl,
            expires_at: now + ttl,
            paused_for_human: None,
        };
        let info = new_lease.to_info(now);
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
        Ok(Reply::Claimed { lease: info })
    }

    fn watch(
        &self,
        raw_machine: &str,
        owner: Owner,
        ttl_seconds: Option<u64>,
        now: Instant,
    ) -> Result<Reply> {
        owner.validate()?;
        let name = parse_name(raw_machine)?;
        let canonical = name.as_str().to_owned();
        if !self.machine_exists(&canonical)? {
            return Err(Error::NotFound(format!("machine {canonical}")));
        }
        let ttl = Duration::from_secs(
            ttl_seconds
                .map(clamp_ttl)
                .unwrap_or_else(|| LeasePolicy::default().clamped_ttl()),
        );
        let mut guard = self.lock_state();
        let entry = guard.watchers.entry(canonical.clone()).or_default();
        if entry.len() >= MAX_WATCHERS_PER_MACHINE {
            return Err(Error::Busy("too many watchers on this machine".into()));
        }
        let lease_id = new_lease_id();
        let lease = ActiveLease {
            id: lease_id.clone(),
            machine: canonical.clone(),
            owner: owner.clone(),
            role: LeaseRole::Watcher,
            disposable: false,
            source_image: None,
            ttl,
            expires_at: now + ttl,
            paused_for_human: None,
        };
        let info = lease.to_info(now);
        entry.push(lease);
        guard.by_id.insert(
            lease_id,
            LeaseLocator {
                machine: canonical.clone(),
                role: LeaseRole::Watcher,
            },
        );
        guard
            .audit
            .record("watch", Some(canonical), Some(owner), "ok");
        Ok(Reply::Watched { lease: info })
    }

    fn machine_exists(&self, name: &str) -> Result<bool> {
        Ok(self
            .backend
            .list_machines()?
            .iter()
            .any(|item| item.name == name))
    }

    pub(super) fn find_machine(&self, name: &str) -> Result<BackendMachine> {
        self.backend
            .list_machines()?
            .into_iter()
            .find(|item| item.name == name)
            .ok_or_else(|| Error::NotFound(format!("machine {name}")))
    }

    pub(super) fn machine_info(&self, name: &str, now: Instant) -> Result<MachineInfo> {
        let raw = self.find_machine(name)?;
        let state = self.lock_state();
        Ok(Self::decorate_machine(raw, &state, now))
    }
}

pub(super) fn parse_name(raw: &str) -> Result<Name> {
    Name::try_from(raw.to_owned())
        .map_err(|_| Error::InvalidRequest(format!("invalid name: {raw}")))
}

fn validate_network_policy(policy: &NetworkPolicy) -> Result<()> {
    if let NetworkPolicy::Allowlist { domains } = policy {
        if domains.len() > MAX_ALLOWLIST_DOMAINS {
            return Err(Error::InvalidRequest(format!(
                "network allowlist exceeds {MAX_ALLOWLIST_DOMAINS} domains"
            )));
        }
        if domains
            .iter()
            .any(|domain| domain.trim().is_empty() || domain.chars().any(char::is_control))
        {
            return Err(Error::InvalidRequest(
                "network allowlist contains an invalid domain".into(),
            ));
        }
    }
    Ok(())
}

pub(super) fn new_lease_id() -> LeaseId {
    LeaseId::new(format!("lease-{}", random_hex(16)))
}

fn random_hex(bytes: usize) -> String {
    let mut raw = vec![0u8; bytes];
    let _ = getrandom::fill(&mut raw);
    let mut out = String::with_capacity(bytes * 2);
    for byte in raw {
        use std::fmt::Write as _;
        let _ = write!(&mut out, "{byte:02x}");
    }
    out
}

#[cfg(test)]
mod tests;
