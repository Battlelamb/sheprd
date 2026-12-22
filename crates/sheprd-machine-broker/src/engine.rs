//! Core broker engine: exclusive driver leases, priority wait queue, human
//! preemption, read-only watchers, disposable image clones, and audit log.

mod claim;
mod install;
mod ops;
mod state;

use crate::{
    Error, Result,
    backend::{Backend, BackendMachine},
};
use sheprd_machine_broker_client::protocol::{
    LeaseId, LeasePolicy, LeaseRole, MAX_ALLOWLIST_DOMAINS, MAX_REASON_BYTES, MachineInfo,
    NetworkPolicy, Owner, OwnerKind, PROTOCOL_VERSION, Reply, Request, clamp_ttl,
};
use sheprd_machine_host::Name;
use state::{ActiveLease, LeaseLocator, LeaseState, MAX_WATCHERS_PER_MACHINE};
use std::{
    sync::{Condvar, Mutex},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

/// Bounded time ownership transitions (`take_over`, `handoff`, `release`) and
/// machine ops wait on a busy machine gate before returning a retryable `Busy`
/// error. Strictly shorter than the client's 30-second default read timeout so
/// ownership never mutates after the caller times out.
pub(super) const OWNERSHIP_WAIT_TIMEOUT: Duration = Duration::from_secs(10);

/// Time source used by [`BrokerEngine`]: real wall clock in production so
/// post-clone and post-transfer lease clocks start after waits/copies finish,
/// or an explicit fixed instant in deterministic unit tests.
#[derive(Clone, Copy, Debug)]
pub(super) enum Clock {
    Real,
    Fixed(Instant),
}

impl Clock {
    pub(super) fn now(self) -> Instant {
        match self {
            Self::Real => Instant::now(),
            Self::Fixed(instant) => instant,
        }
    }
}

/// RAII guard holding one machine's exclusive operation gate.
pub(super) struct MachineGateGuard<'a, B: Backend> {
    engine: &'a BrokerEngine<B>,
    machine: String,
}

impl<B: Backend> Drop for MachineGateGuard<'_, B> {
    fn drop(&mut self) {
        self.engine.lock_state().busy_machines.remove(&self.machine);
        self.engine.notify.notify_all();
    }
}

/// Shared broker coordinator parameterized over a [`Backend`].
pub struct BrokerEngine<B: Backend> {
    backend: B,
    boot_id: String,
    capacity_lock: Mutex<()>,
    state: Mutex<LeaseState>,
    notify: Condvar,
    install: Mutex<install::Slot>,
}

impl<B: Backend> BrokerEngine<B> {
    pub fn new(backend: B) -> Self {
        let boot_id = random_hex(8).unwrap_or_else(|_| {
            let nanos = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|duration| duration.as_nanos())
                .unwrap_or(0);
            format!("{:08x}{:08x}", std::process::id(), nanos as u32)
        });
        Self {
            backend,
            boot_id,
            capacity_lock: Mutex::new(()),
            state: Mutex::new(LeaseState::default()),
            notify: Condvar::new(),
            install: Mutex::default(),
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
        self.handle_with_clock(request, Clock::Real)
    }

    /// Dispatches one wire [`Request`] against an explicit `now` timestamp
    /// (used directly in deterministic unit tests).
    pub fn handle_at(&self, request: Request, now: Instant) -> Result<Reply> {
        self.handle_with_clock(request, Clock::Fixed(now))
    }

    fn handle_with_clock(&self, request: Request, clock: Clock) -> Result<Reply> {
        self.reap_expired(clock.now());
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
                let machines = self.build_machine_list(clock.now())?;
                let images = self.backend.list_images()?;
                let capacity = self.backend.capacity()?;
                Ok(Reply::Status {
                    machines,
                    images,
                    capacity,
                    install: self.install_info(),
                })
            }
            Request::ListMachines => Ok(Reply::Machines {
                machines: self.build_machine_list(clock.now())?,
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
            } => self.claim(target, owner, policy, clock),
            Request::Renew {
                lease_id,
                ttl_seconds,
            } => self.renew(&lease_id, ttl_seconds, clock.now()),
            Request::Release { lease_id } => self.release(&lease_id),
            Request::TakeOver {
                machine,
                owner,
                ttl_seconds,
                keep_machine,
            } => self.take_over(&machine, owner, ttl_seconds, keep_machine, clock),
            Request::PauseForHuman { lease_id, reason } => {
                self.pause_for_human(&lease_id, reason, clock.now())
            }
            Request::Handoff {
                lease_id,
                to,
                ttl_seconds,
            } => self.handoff(&lease_id, to, ttl_seconds, clock),
            Request::Watch {
                machine,
                owner,
                ttl_seconds,
            } => self.watch(&machine, owner, ttl_seconds, clock.now()),
            #[cfg(any(target_os = "linux", target_os = "macos"))]
            Request::Configure {
                lease_id,
                cpus,
                memory_gib,
                display,
            } => {
                let patch = sheprd_machine_host::Patch {
                    cpus,
                    memory_gib,
                    display: display.map(|s| s.parse()).transpose()?,
                };
                self.configure(&lease_id, patch, clock)
            }
            #[cfg(not(any(target_os = "linux", target_os = "macos")))]
            Request::Configure { .. } => Err(Error::Unsupported(
                "VM configuration requires macOS or Linux".into(),
            )),
            Request::Start { lease_id } => self.start_machine(&lease_id, clock),
            Request::Suspend { lease_id } => self.suspend_machine(&lease_id, clock),
            Request::Stop { lease_id, force } => self.stop_machine(&lease_id, force, clock),
            Request::Snapshot { lease_id, image } => self.snapshot(&lease_id, &image, clock),
            Request::Fork {
                lease_id,
                name,
                owner,
                ttl_seconds,
            } => self.fork(&lease_id, &name, owner, ttl_seconds, clock),
            Request::Agent { lease_id, request } => self.agent(&lease_id, request, clock),
            Request::EmergencyDisconnect { owner, reason } => {
                self.emergency_disconnect(owner, reason)
            }
            Request::CreateLinux { owner, name, image } => self.create_linux(owner, name, image),
            Request::CancelInstall { owner } => self.cancel_install(owner),
            Request::Audit { since, limit } => {
                self.settle_install();
                let entries = self.lock_state().audit.list(since, limit);
                Ok(Reply::Audit { entries })
            }
        }
    }

    /// Acquires the per-machine operation gate with an optional bounded wait.
    pub(super) fn acquire_machine_gate(
        &self,
        machine: &str,
        timeout: Option<Duration>,
    ) -> Result<MachineGateGuard<'_, B>> {
        let deadline = timeout.map(|limit| Instant::now() + limit);
        let mut guard = self.lock_state();
        loop {
            if !guard.busy_machines.contains(machine) {
                guard.busy_machines.insert(machine.to_owned());
                return Ok(MachineGateGuard {
                    engine: self,
                    machine: machine.to_owned(),
                });
            }
            match deadline {
                Some(limit) => {
                    let now = Instant::now();
                    if now >= limit {
                        return Err(Error::Busy(format!(
                            "{machine} has an in-flight operation; retry"
                        )));
                    }
                    let slice = limit
                        .saturating_duration_since(now)
                        .min(Duration::from_millis(100));
                    let (next, _) = self
                        .notify
                        .wait_timeout(guard, slice)
                        .unwrap_or_else(std::sync::PoisonError::into_inner);
                    guard = next;
                }
                None => {
                    let next = self
                        .notify
                        .wait(guard)
                        .unwrap_or_else(std::sync::PoisonError::into_inner);
                    guard = next;
                }
            }
        }
    }

    /// Expires idle leases and drains any queued disposable clone deletions
    /// (including retries of earlier failed stops/deletes).
    pub fn reap_expired(&self, now: Instant) -> Vec<String> {
        let _ = self.lock_state().prune_expired(now);
        self.drain_pending_deletes()
    }

    /// Safely stops and deletes all machines queued in `pending_deletes`.
    /// Machines stay in `pending_deletes` (blocked from claims/take_over) until
    /// stop and disk deletion both succeed, so failures retry cleanly later.
    fn drain_pending_deletes(&self) -> Vec<String> {
        let candidates: Vec<String> = {
            let state = self.lock_state();
            state
                .pending_deletes
                .iter()
                .filter(|name| {
                    !state.in_progress_deletes.contains(*name) && !state.has_machine_in_flight(name)
                })
                .cloned()
                .collect()
        };
        if candidates.is_empty() {
            return Vec::new();
        }
        let mut deleted = Vec::new();
        for name in candidates {
            if self.delete_pending_clone(&name, None).unwrap_or(false) {
                deleted.push(name);
            }
        }
        if !deleted.is_empty() {
            self.notify.notify_all();
        }
        deleted
    }

    fn delete_pending_clone(&self, name: &str, owner: Option<Owner>) -> Result<bool> {
        let _gate = self.acquire_machine_gate(name, Some(Duration::from_secs(1)))?;
        {
            let mut state = self.lock_state();
            if !state.pending_deletes.contains(name)
                || state.in_progress_deletes.contains(name)
                || state.drivers.contains_key(name)
                || state.has_machine_in_flight(name)
            {
                return Ok(false);
            }
            state.in_progress_deletes.insert(name.to_owned());
        }

        let outcome = self.stop_and_delete_clone_disk(name);
        let mut state = self.lock_state();
        state.in_progress_deletes.remove(name);
        match outcome {
            Ok(()) => {
                state.pending_deletes.remove(name);
                state.disposable_machines.remove(name);
                state
                    .audit
                    .record("disposable_delete", Some(name.to_owned()), owner, "ok");
                Ok(true)
            }
            Err(error) => {
                // Keep `name` in `pending_deletes` so no client can claim it and
                // subsequent reap passes retry the stop/delete.
                tracing::warn!(machine = %name, %error, "Disposable clone cleanup deferred for retry");
                Err(error)
            }
        }
    }

    fn stop_and_delete_clone_disk(&self, name: &str) -> Result<()> {
        let parsed = parse_name(name)?;
        if let Err(stop_error) = self.backend.stop(&parsed, true) {
            // Never delete a disk while the VM is still live; retry later.
            let still_live = self
                .backend
                .list_machines()
                .map(|list| {
                    list.iter()
                        .any(|item| item.name == name && item.state.is_live())
                })
                .unwrap_or(true);
            if still_live {
                return Err(stop_error);
            }
        }
        self.backend.delete_machine(&parsed)
    }

    fn lock_state(&self) -> std::sync::MutexGuard<'_, LeaseState> {
        self.state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    fn lock_capacity(&self) -> std::sync::MutexGuard<'_, ()> {
        self.capacity_lock
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    fn build_machine_list(&self, now: Instant) -> Result<Vec<MachineInfo>> {
        let raw = self.backend.list_machines()?;
        let state = self.lock_state();
        Ok(raw
            .into_iter()
            .filter(|item| !state.pending_deletes.contains(&item.name))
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

    fn release(&self, lease_id: &LeaseId) -> Result<Reply> {
        let target_machine = self.lock_state().lookup_machine(lease_id)?;
        let (machine, owner, delete_clone) = {
            let _gate = self.acquire_machine_gate(&target_machine, Some(OWNERSHIP_WAIT_TIMEOUT))?;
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

    fn take_over(
        &self,
        raw_machine: &str,
        owner: Owner,
        ttl_seconds: Option<u64>,
        keep_machine: bool,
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
            if let Some(previous) = guard.drivers.remove(&canonical) {
                guard.by_id.remove(&previous.id);
                let reason = format!("taken over by {}", owner.label);
                guard.record_preempted(previous.id, reason);
                guard.audit.record(
                    "preempted",
                    Some(canonical.clone()),
                    Some(previous.owner),
                    format!("preempted by {}", owner.label),
                );
                (previous.disposable, previous.source_image, previous.network)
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
        let (disposable, source_image, outcome) = if keep_machine && prev_disposable {
            guard.disposable_machines.remove(&canonical);
            (false, None, "ok (preserved)")
        } else if keep_machine {
            guard.disposable_machines.remove(&canonical);
            (false, prev_source_image, "ok")
        } else {
            (prev_disposable, prev_source_image, "ok")
        };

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
        clock: Clock,
    ) -> Result<Reply> {
        to.validate()?;
        let machine = self.lock_state().lookup_machine(lease_id)?;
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

        let ttl = ttl_seconds
            .map(|seconds| Duration::from_secs(clamp_ttl(seconds)))
            .unwrap_or(old.ttl);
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
        let lease_id = new_lease_id()?;
        let mut guard = self.lock_state();
        if guard.pending_deletes.contains(&canonical) {
            return Err(Error::NotFound(format!("machine {canonical}")));
        }
        if guard.pending_clones.contains(&canonical) {
            return Err(Error::Busy(format!("{canonical} is being created")));
        }
        let entry = guard.watchers.entry(canonical.clone()).or_default();
        if entry.len() >= MAX_WATCHERS_PER_MACHINE {
            return Err(Error::Busy("too many watchers on this machine".into()));
        }
        let lease = ActiveLease {
            id: lease_id.clone(),
            machine: canonical.clone(),
            owner: owner.clone(),
            role: LeaseRole::Watcher,
            disposable: false,
            source_image: None,
            network: NetworkPolicy::HostNat,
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

    fn find_machine(&self, name: &str) -> Result<BackendMachine> {
        self.backend
            .list_machines()?
            .into_iter()
            .find(|item| item.name == name)
            .ok_or_else(|| Error::NotFound(format!("machine {name}")))
    }

    fn machine_info(&self, name: &str, now: Instant) -> Result<MachineInfo> {
        let raw = self.find_machine(name)?;
        let state = self.lock_state();
        Ok(Self::decorate_machine(raw, &state, now))
    }
}

fn parse_name(raw: &str) -> Result<Name> {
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

fn new_lease_id() -> Result<LeaseId> {
    Ok(LeaseId::new(format!("lease-{}", random_hex(16)?)))
}

fn random_hex(bytes: usize) -> Result<String> {
    let mut raw = vec![0u8; bytes];
    getrandom::fill(&mut raw).map_err(|error| Error::Randomness(error.to_string()))?;
    let mut out = String::with_capacity(bytes * 2);
    for byte in raw {
        use std::fmt::Write as _;
        let _ = write!(&mut out, "{byte:02x}");
    }
    Ok(out)
}

#[cfg(test)]
mod tests;
