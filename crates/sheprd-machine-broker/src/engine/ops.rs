//! Machine lifecycle and guest-agent operations guarded by broker leases.

use super::{
    BrokerEngine, new_lease_id, parse_name,
    state::{ActiveLease, LeaseLocator},
};
use crate::{Error, Result, backend::Backend};
use sheprd_machine_broker_client::protocol::{
    ImageInfo, LeaseId, LeasePolicy, LeaseRole, Owner, Reply, clamp_ttl,
};
use sheprd_machine_host::Name;
use sheprd_machine_protocol::Request as AgentRequest;
use std::time::{Duration, Instant};

impl<B: Backend> BrokerEngine<B> {
    pub(super) fn require_driver(&self, lease_id: &LeaseId, now: Instant) -> Result<(Name, Owner)> {
        let mut guard = self.lock_state();
        let lease = guard.find_lease_mut(lease_id)?;
        if lease.role != LeaseRole::Driver {
            return Err(Error::Unauthorized(
                "watcher leases are read-only; claim a driver lease first".into(),
            ));
        }
        lease.expires_at = now + lease.ttl;
        let name = parse_name(&lease.machine)?;
        Ok((name, lease.owner.clone()))
    }

    pub(super) fn start_machine(&self, lease_id: &LeaseId, now: Instant) -> Result<Reply> {
        let (name, owner) = self.require_driver(lease_id, now)?;
        let current = self.find_machine(name.as_str())?;
        if !current.state.is_live() {
            let cap = self.backend.capacity()?;
            if cap.available == 0 {
                return Err(Error::CapacityFull(format!(
                    "all {} VM slots are in use ({} managed, {} external)",
                    cap.limit, cap.in_use, cap.other_vms
                )));
            }
            self.backend.start(&name)?;
        }
        self.lock_state()
            .audit
            .record("start", Some(name.as_str().to_owned()), Some(owner), "ok");
        let machine = self.machine_info(name.as_str(), now)?;
        Ok(Reply::Machine { machine })
    }

    pub(super) fn suspend_machine(&self, lease_id: &LeaseId, now: Instant) -> Result<Reply> {
        let (name, owner) = self.require_driver(lease_id, now)?;
        self.backend.suspend(&name)?;
        self.lock_state().audit.record(
            "suspend",
            Some(name.as_str().to_owned()),
            Some(owner),
            "ok",
        );
        self.notify.notify_all();
        let machine = self.machine_info(name.as_str(), now)?;
        Ok(Reply::Machine { machine })
    }

    pub(super) fn stop_machine(
        &self,
        lease_id: &LeaseId,
        force: bool,
        now: Instant,
    ) -> Result<Reply> {
        let (name, owner) = self.require_driver(lease_id, now)?;
        self.backend.stop(&name, force)?;
        self.lock_state().audit.record(
            if force { "stop_force" } else { "stop" },
            Some(name.as_str().to_owned()),
            Some(owner),
            "ok",
        );
        self.notify.notify_all();
        let machine = self.machine_info(name.as_str(), now)?;
        Ok(Reply::Machine { machine })
    }

    pub(super) fn snapshot(
        &self,
        lease_id: &LeaseId,
        raw_image: &str,
        now: Instant,
    ) -> Result<Reply> {
        let (name, owner) = self.require_driver(lease_id, now)?;
        let image = parse_name(raw_image)?;
        let current = self.find_machine(name.as_str())?;
        if current.state.is_live() {
            return Err(Error::MachineRunning(name.as_str().to_owned()));
        }
        let info: ImageInfo = self.backend.save_image(&name, &image)?;
        self.lock_state().audit.record(
            "snapshot",
            Some(name.as_str().to_owned()),
            Some(owner),
            format!("saved image {}", info.name),
        );
        Ok(Reply::Image { image: info })
    }

    pub(super) fn fork(
        &self,
        lease_id: &LeaseId,
        raw_new_name: &str,
        owner: Owner,
        ttl_seconds: Option<u64>,
        now: Instant,
    ) -> Result<Reply> {
        owner.validate()?;
        let (source, caller) = self.require_driver(lease_id, now)?;
        let new_name = parse_name(raw_new_name)?;
        let current = self.find_machine(source.as_str())?;
        if current.state.is_live() {
            return Err(Error::MachineRunning(source.as_str().to_owned()));
        }
        self.backend.fork_machine(&source, &new_name)?;
        let ttl = Duration::from_secs(
            ttl_seconds
                .map(clamp_ttl)
                .unwrap_or_else(|| LeasePolicy::default().clamped_ttl()),
        );
        let new_str = new_name.as_str().to_owned();
        let mut guard = self.lock_state();
        let new_id = new_lease_id();
        let lease = ActiveLease {
            id: new_id.clone(),
            machine: new_str.clone(),
            owner,
            role: LeaseRole::Driver,
            disposable: false,
            source_image: None,
            ttl,
            expires_at: now + ttl,
            paused_for_human: None,
        };
        let info = lease.to_info(now);
        guard.by_id.insert(
            new_id,
            LeaseLocator {
                machine: new_str.clone(),
                role: LeaseRole::Driver,
            },
        );
        guard.drivers.insert(new_str.clone(), lease);
        guard.audit.record(
            "fork",
            Some(new_str),
            Some(caller),
            format!("forked from {}", source.as_str()),
        );
        Ok(Reply::Claimed { lease: info })
    }

    pub(super) fn agent(
        &self,
        lease_id: &LeaseId,
        request: AgentRequest,
        now: Instant,
    ) -> Result<Reply> {
        let (name, owner) = {
            let mut guard = self.lock_state();
            let lease = guard.find_lease_mut(lease_id)?;
            if lease.role == LeaseRole::Watcher && !request.is_read_only() {
                return Err(Error::Unauthorized(
                    "watcher leases may only send read-only agent requests (hello, screenshot, frame)"
                        .into(),
                ));
            }
            lease.expires_at = now + lease.ttl;
            (parse_name(&lease.machine)?, lease.owner.clone())
        };
        let op_name = agent_op_name(&request);
        let payload = self.backend.agent_request(&name, &request)?;
        // Never log typed text, keys, argv, or command output.
        self.lock_state()
            .audit
            .record(op_name, Some(name.as_str().to_owned()), Some(owner), "ok");
        Ok(Reply::Agent { payload })
    }
}

fn agent_op_name(request: &AgentRequest) -> &'static str {
    match request {
        AgentRequest::Hello => "agent:hello",
        AgentRequest::Exec { .. } => "agent:exec",
        AgentRequest::Screenshot => "agent:screenshot",
        AgentRequest::Frame { .. } => "agent:frame",
        AgentRequest::Stream { .. } => "agent:stream",
        AgentRequest::Click { .. } => "agent:click",
        AgentRequest::Scroll { .. } => "agent:scroll",
        AgentRequest::Drag { .. } => "agent:drag",
        AgentRequest::Move { .. } => "agent:move",
        AgentRequest::Type { .. } => "agent:type",
        AgentRequest::Key { .. } => "agent:key",
    }
}
