mod concurrency;
mod hand_back;
mod install;
mod manage;
mod rules;

pub(crate) use suite::FakeBackend;

#[allow(clippy::expect_used)]
pub(crate) mod suite {
    use super::super::*;
    use crate::backend::{Backend, BackendMachine};
    use serde_json::json;
    use sheprd_machine_broker_client::protocol::{
        CapacityInfo, ClaimTarget, ErrorCode, GuestOs, ImageInfo, LeasePolicy, MachineState, Owner,
        OwnerKind,
    };
    use sheprd_machine_protocol::Request as AgentRequest;
    use std::{
        collections::BTreeMap,
        sync::{Arc, Mutex},
        thread,
    };

    #[derive(Clone, Default)]
    pub(crate) struct FakeBackend {
        inner: Arc<Mutex<FakeState>>,
    }

    struct FakeState {
        machines: BTreeMap<String, BackendMachine>,
        images: BTreeMap<String, ImageInfo>,
        limit: u32,
        other_vms: u32,
        agent_calls: Vec<(String, String)>,
        installs: Vec<Arc<crate::install::Install>>,
    }

    impl Default for FakeState {
        fn default() -> Self {
            Self {
                machines: BTreeMap::new(),
                images: BTreeMap::new(),
                limit: 2,
                other_vms: 0,
                agent_calls: Vec::new(),
                installs: Vec::new(),
            }
        }
    }

    impl FakeBackend {
        /// Installs begun, for a test to drive as the worker would.
        pub(crate) fn installs(&self) -> Vec<Arc<crate::install::Install>> {
            self.inner.lock().expect("lock").installs.clone()
        }

        pub(crate) fn with_machine(self, name: &str, state: MachineState) -> Self {
            self.inner.lock().expect("lock").machines.insert(
                name.to_owned(),
                BackendMachine {
                    name: name.to_owned(),
                    guest_os: GuestOs::Macos,
                    state,
                    saved: false,
                    ready: true,
                    disk_bytes: 1024,
                },
            );
            self
        }

        pub(crate) fn with_image(self, name: &str) -> Self {
            self.inner.lock().expect("lock").images.insert(
                name.to_owned(),
                ImageInfo {
                    name: name.to_owned(),
                    guest_os: GuestOs::Macos,
                    disk_bytes: 4096,
                },
            );
            self
        }

        pub(crate) fn with_limit(self, limit: u32, other_vms: u32) -> Self {
            let mut state = self.inner.lock().expect("lock");
            state.limit = limit;
            state.other_vms = other_vms;
            drop(state);
            self
        }
    }

    impl Backend for FakeBackend {
        fn list_machines(&self) -> Result<Vec<BackendMachine>> {
            Ok(self
                .inner
                .lock()
                .expect("lock")
                .machines
                .values()
                .cloned()
                .collect())
        }

        fn list_images(&self) -> Result<Vec<ImageInfo>> {
            Ok(self
                .inner
                .lock()
                .expect("lock")
                .images
                .values()
                .cloned()
                .collect())
        }

        fn capacity(&self) -> Result<CapacityInfo> {
            let state = self.inner.lock().expect("lock");
            let in_use = state
                .machines
                .values()
                .filter(|machine| machine.state.is_live())
                .count() as u32;
            Ok(CapacityInfo::new(in_use, state.other_vms, state.limit))
        }

        fn create_from_image(&self, name: &Name, image: &Name) -> Result<()> {
            let mut state = self.inner.lock().expect("lock");
            if !state.images.contains_key(image.as_str()) {
                return Err(Error::NotFound(image.as_str().to_owned()));
            }
            if state.machines.contains_key(name.as_str()) {
                return Err(Error::AlreadyExists(name.as_str().to_owned()));
            }
            state.machines.insert(
                name.as_str().to_owned(),
                BackendMachine {
                    name: name.as_str().to_owned(),
                    guest_os: GuestOs::Macos,
                    state: MachineState::Stopped,
                    saved: false,
                    ready: true,
                    disk_bytes: 2048,
                },
            );
            Ok(())
        }

        fn fork_machine(&self, source: &Name, name: &Name) -> Result<()> {
            let mut state = self.inner.lock().expect("lock");
            let original = state
                .machines
                .get(source.as_str())
                .cloned()
                .ok_or_else(|| Error::NotFound(source.as_str().to_owned()))?;
            if state.machines.contains_key(name.as_str()) {
                return Err(Error::AlreadyExists(name.as_str().to_owned()));
            }
            state.machines.insert(
                name.as_str().to_owned(),
                BackendMachine {
                    name: name.as_str().to_owned(),
                    state: MachineState::Stopped,
                    ..original
                },
            );
            Ok(())
        }

        fn delete_machine(&self, name: &Name) -> Result<()> {
            self.inner
                .lock()
                .expect("lock")
                .machines
                .remove(name.as_str());
            Ok(())
        }

        fn rename_machine(&self, name: &Name, new_name: &Name) -> Result<()> {
            let mut state = self.inner.lock().expect("lock");
            if state.machines.contains_key(new_name.as_str()) {
                return Err(Error::AlreadyExists(new_name.as_str().to_owned()));
            }
            let mut machine = state
                .machines
                .remove(name.as_str())
                .ok_or_else(|| Error::NotFound(name.as_str().to_owned()))?;
            machine.name = new_name.as_str().to_owned();
            state.machines.insert(machine.name.clone(), machine);
            Ok(())
        }

        fn delete_image(&self, image: &Name) -> Result<()> {
            self.inner
                .lock()
                .expect("lock")
                .images
                .remove(image.as_str());
            Ok(())
        }

        fn rename_image(&self, image: &Name, new_name: &Name) -> Result<()> {
            let mut state = self.inner.lock().expect("lock");
            let mut info = state
                .images
                .remove(image.as_str())
                .ok_or_else(|| Error::NotFound(image.as_str().to_owned()))?;
            info.name = new_name.as_str().to_owned();
            state.images.insert(info.name.clone(), info);
            Ok(())
        }

        fn save_image(&self, machine: &Name, image: &Name) -> Result<ImageInfo> {
            let mut state = self.inner.lock().expect("lock");
            if !state.machines.contains_key(machine.as_str()) {
                return Err(Error::NotFound(machine.as_str().to_owned()));
            }
            if state.images.contains_key(image.as_str()) {
                return Err(Error::AlreadyExists(image.as_str().to_owned()));
            }
            let info = ImageInfo {
                name: image.as_str().to_owned(),
                guest_os: GuestOs::Macos,
                disk_bytes: 2048,
            };
            state.images.insert(image.as_str().to_owned(), info.clone());
            Ok(info)
        }

        fn start(&self, name: &Name) -> Result<MachineState> {
            let mut state = self.inner.lock().expect("lock");
            let machine = state
                .machines
                .get_mut(name.as_str())
                .ok_or_else(|| Error::NotFound(name.as_str().to_owned()))?;
            machine.state = MachineState::Running;
            Ok(MachineState::Running)
        }

        fn suspend(&self, name: &Name) -> Result<MachineState> {
            let mut state = self.inner.lock().expect("lock");
            let machine = state
                .machines
                .get_mut(name.as_str())
                .ok_or_else(|| Error::NotFound(name.as_str().to_owned()))?;
            machine.state = MachineState::Stopped;
            machine.saved = true;
            Ok(MachineState::Stopped)
        }

        fn stop(&self, name: &Name, _force: bool) -> Result<MachineState> {
            let mut state = self.inner.lock().expect("lock");
            let machine = state
                .machines
                .get_mut(name.as_str())
                .ok_or_else(|| Error::NotFound(name.as_str().to_owned()))?;
            machine.state = MachineState::Stopped;
            Ok(MachineState::Stopped)
        }

        fn agent_request(&self, name: &Name, request: &AgentRequest) -> Result<serde_json::Value> {
            let mut state = self.inner.lock().expect("lock");
            let machine = state
                .machines
                .get(name.as_str())
                .ok_or_else(|| Error::NotFound(name.as_str().to_owned()))?;
            if !machine.state.is_live() {
                return Err(Error::MachineNotRunning(name.as_str().to_owned()));
            }
            state
                .agent_calls
                .push((name.as_str().to_owned(), format!("{request:?}")));
            Ok(match request {
                AgentRequest::Hello => json!({
                    "ok": true,
                    "version": 1,
                    "width": 1280,
                    "height": 800,
                    "scale": 2.0,
                    "accessibility": true,
                    "screen_recording": true
                }),
                AgentRequest::Exec { .. } => json!({
                    "ok": true,
                    "status": 0,
                    "stdout": "Darwin\n",
                    "stderr": "",
                    "truncated": false,
                    "timed_out": false
                }),
                _ => json!({ "ok": true }),
            })
        }

        fn begin_linux_install(&self, install: Arc<crate::install::Install>) -> Result<()> {
            self.inner.lock().expect("lock").installs.push(install);
            Ok(())
        }

        fn begin_macos_install(&self, install: Arc<crate::install::Install>) -> Result<()> {
            self.begin_linux_install(install)
        }
    }

    fn owner(id: &str, kind: OwnerKind) -> Owner {
        Owner::new(id, id, kind).expect("valid owner")
    }

    #[test]
    fn exclusive_driver_claim_blocks_second_caller_until_released_or_expired() {
        let engine =
            BrokerEngine::new(FakeBackend::default().with_machine("dev", MachineState::Stopped));
        let t0 = Instant::now();
        let Reply::Claimed { lease } = engine
            .handle_at(
                Request::Claim {
                    target: ClaimTarget::Machine { name: "dev".into() },
                    owner: owner("moltis-1", OwnerKind::Agent),
                    policy: LeasePolicy {
                        ttl_seconds: 30,
                        ..LeasePolicy::default()
                    },
                },
                t0,
            )
            .expect("first claim succeeds")
        else {
            panic!("expected claimed");
        };

        let busy = engine
            .handle_at(
                Request::Claim {
                    target: ClaimTarget::Machine { name: "dev".into() },
                    owner: owner("moltis-2", OwnerKind::Agent),
                    policy: LeasePolicy::default(),
                },
                t0 + Duration::from_secs(10),
            )
            .expect_err("second claim must fail");
        assert_eq!(busy.to_wire().0, ErrorCode::Busy);

        // After TTL expires, the second caller can claim without anyone releasing.
        let Reply::Claimed { lease: second } = engine
            .handle_at(
                Request::Claim {
                    target: ClaimTarget::Machine { name: "dev".into() },
                    owner: owner("moltis-2", OwnerKind::Agent),
                    policy: LeasePolicy::default(),
                },
                t0 + Duration::from_secs(31),
            )
            .expect("expired lease frees machine")
        else {
            panic!("expected claimed");
        };
        assert_ne!(lease.lease_id, second.lease_id);
    }

    #[test]
    fn human_take_over_preempts_agent_with_typed_preempted_error() {
        let engine =
            BrokerEngine::new(FakeBackend::default().with_machine("work", MachineState::Running));
        let t0 = Instant::now();
        let Reply::Claimed { lease: agent_lease } = engine
            .handle_at(
                Request::Claim {
                    target: ClaimTarget::Machine {
                        name: "work".into(),
                    },
                    owner: owner("moltis-1", OwnerKind::Agent),
                    policy: LeasePolicy::default(),
                },
                t0,
            )
            .expect("agent claim")
        else {
            panic!("expected claimed");
        };

        // Another agent cannot call take_over.
        let denied = engine
            .handle_at(
                Request::TakeOver {
                    machine: "work".into(),
                    owner: owner("moltis-2", OwnerKind::Agent),
                    ttl_seconds: None,
                    keep_machine: false,
                    keep_driver: false,
                },
                t0,
            )
            .expect_err("agent take_over refused");
        assert_eq!(denied.to_wire().0, ErrorCode::Unauthorized);

        // Human takes over immediately.
        let Reply::Claimed { lease: human_lease } = engine
            .handle_at(
                Request::TakeOver {
                    machine: "work".into(),
                    owner: owner("menubar", OwnerKind::Human),
                    ttl_seconds: Some(120),
                    keep_machine: false,
                    keep_driver: false,
                },
                t0,
            )
            .expect("human take_over succeeds")
        else {
            panic!("expected claimed");
        };
        assert_eq!(human_lease.owner.kind, OwnerKind::Human);

        // Displaced agent gets typed Preempted on its next call.
        let preempted = engine
            .handle_at(
                Request::Agent {
                    lease_id: agent_lease.lease_id,
                    request: AgentRequest::Hello,
                },
                t0,
            )
            .expect_err("displaced agent must be preempted");
        assert_eq!(preempted.to_wire().0, ErrorCode::Preempted);
    }

    #[test]
    fn watchers_can_read_but_cannot_mutate_or_drive() {
        let engine =
            BrokerEngine::new(FakeBackend::default().with_machine("work", MachineState::Running));
        let t0 = Instant::now();
        let Reply::Watched { lease } = engine
            .handle_at(
                Request::Watch {
                    machine: "work".into(),
                    owner: owner("viewer", OwnerKind::Agent),
                    ttl_seconds: None,
                },
                t0,
            )
            .expect("watch")
        else {
            panic!("expected watched");
        };

        // Read-only agent call succeeds.
        engine
            .handle_at(
                Request::Agent {
                    lease_id: lease.lease_id.clone(),
                    request: AgentRequest::Hello,
                },
                t0,
            )
            .expect("watcher hello allowed");

        // Mutating agent call is refused.
        let err = engine
            .handle_at(
                Request::Agent {
                    lease_id: lease.lease_id.clone(),
                    request: AgentRequest::Type {
                        text: "secret".into(),
                    },
                },
                t0,
            )
            .expect_err("watcher typing must be refused");
        assert_eq!(err.to_wire().0, ErrorCode::Unauthorized);

        // Lifecycle call is refused.
        let err = engine
            .handle_at(
                Request::Stop {
                    lease_id: lease.lease_id,
                    force: false,
                },
                t0,
            )
            .expect_err("watcher stop must be refused");
        assert_eq!(err.to_wire().0, ErrorCode::Unauthorized);
    }

    #[test]
    fn disposable_image_clone_is_deleted_on_release_and_on_expiry() {
        let engine = BrokerEngine::new(FakeBackend::default().with_image("macos-clean"));
        let t0 = Instant::now();

        let Reply::Claimed { lease } = engine
            .handle_at(
                Request::Claim {
                    target: ClaimTarget::Image {
                        image: "macos-clean".into(),
                        name_prefix: Some("moltis".into()),
                    },
                    owner: owner("moltis-1", OwnerKind::Agent),
                    policy: LeasePolicy::disposable(30),
                },
                t0,
            )
            .expect("image claim")
        else {
            panic!("expected claimed");
        };
        assert!(lease.disposable);
        assert!(lease.machine.starts_with("moltis-"));
        assert_eq!(engine.backend().list_machines().expect("list").len(), 1);

        let Reply::Released { deleted, .. } = engine
            .handle_at(
                Request::Release {
                    lease_id: lease.lease_id,
                },
                t0,
            )
            .expect("release")
        else {
            panic!("expected released");
        };
        assert!(deleted);
        assert!(engine.backend().list_machines().expect("list").is_empty());

        // Claim another disposable clone and let it expire without releasing.
        let Reply::Claimed { lease: second } = engine
            .handle_at(
                Request::Claim {
                    target: ClaimTarget::Image {
                        image: "macos-clean".into(),
                        name_prefix: None,
                    },
                    owner: owner("moltis-2", OwnerKind::Agent),
                    policy: LeasePolicy::disposable(10),
                },
                t0,
            )
            .expect("second image claim")
        else {
            panic!("expected claimed");
        };
        let reaped = engine.reap_expired(t0 + Duration::from_secs(11));
        assert_eq!(reaped, vec![second.machine]);
        assert!(engine.backend().list_machines().expect("list").is_empty());
    }

    #[test]
    fn pause_for_human_and_handoff_preserve_machine_and_rotate_lease_id() {
        let engine =
            BrokerEngine::new(FakeBackend::default().with_machine("dev", MachineState::Running));
        let t0 = Instant::now();
        let Reply::Claimed { lease } = engine
            .handle_at(
                Request::Claim {
                    target: ClaimTarget::Machine { name: "dev".into() },
                    owner: owner("ms-hub", OwnerKind::Agent),
                    policy: LeasePolicy::default(),
                },
                t0,
            )
            .expect("claim")
        else {
            panic!("expected claimed");
        };

        let Reply::PausedForHuman { lease: paused } = engine
            .handle_at(
                Request::PauseForHuman {
                    lease_id: lease.lease_id.clone(),
                    reason: "Sign in to Apple Account".into(),
                },
                t0,
            )
            .expect("pause")
        else {
            panic!("expected paused");
        };
        assert_eq!(
            paused.paused_for_human.as_deref(),
            Some("Sign in to Apple Account")
        );

        let Reply::Claimed { lease: handed } = engine
            .handle_at(
                Request::Handoff {
                    lease_id: lease.lease_id.clone(),
                    to: owner("sheprd-chat", OwnerKind::Human),
                    ttl_seconds: Some(300),
                },
                t0,
            )
            .expect("handoff")
        else {
            panic!("expected claimed");
        };
        assert_ne!(handed.lease_id, lease.lease_id);
        assert!(handed.paused_for_human.is_none());

        // Old lease ID is now invalid.
        let expired = engine
            .handle_at(
                Request::Renew {
                    lease_id: lease.lease_id,
                    ttl_seconds: None,
                },
                t0,
            )
            .expect_err("old lease must fail");
        assert_eq!(expired.to_wire().0, ErrorCode::LeaseExpired);
    }

    #[test]
    fn capacity_full_refuses_start_when_other_vms_occupy_slots() {
        let engine = BrokerEngine::new(
            FakeBackend::default()
                .with_machine("dev", MachineState::Stopped)
                .with_limit(2, 2),
        );
        let t0 = Instant::now();
        let Reply::Claimed { lease } = engine
            .handle_at(
                Request::Claim {
                    target: ClaimTarget::Machine { name: "dev".into() },
                    owner: owner("moltis", OwnerKind::Agent),
                    policy: LeasePolicy::default(),
                },
                t0,
            )
            .expect("claim")
        else {
            panic!("expected claimed");
        };
        let err = engine
            .handle_at(
                Request::Start {
                    lease_id: lease.lease_id,
                },
                t0,
            )
            .expect_err("start must fail when 2 external VMs run");
        assert_eq!(err.to_wire().0, ErrorCode::CapacityFull);
    }

    #[test]
    fn audit_log_never_records_typed_text_or_exec_arguments() {
        let engine =
            BrokerEngine::new(FakeBackend::default().with_machine("dev", MachineState::Running));
        let t0 = Instant::now();
        let Reply::Claimed { lease } = engine
            .handle_at(
                Request::Claim {
                    target: ClaimTarget::Machine { name: "dev".into() },
                    owner: owner("moltis", OwnerKind::Agent),
                    policy: LeasePolicy::default(),
                },
                t0,
            )
            .expect("claim")
        else {
            panic!("expected claimed");
        };
        engine
            .handle_at(
                Request::Agent {
                    lease_id: lease.lease_id.clone(),
                    request: AgentRequest::Type {
                        text: "SUPER-SECRET-PASSWORD".into(),
                    },
                },
                t0,
            )
            .expect("type");
        engine
            .handle_at(
                Request::Agent {
                    lease_id: lease.lease_id,
                    request: AgentRequest::Exec {
                        argv: vec!["echo".into(), "TOP-SECRET-TOKEN".into()],
                        cwd: None,
                        timeout_ms: 5000,
                    },
                },
                t0,
            )
            .expect("exec");

        let Reply::Audit { entries } = engine
            .handle_at(
                Request::Audit {
                    since: None,
                    limit: None,
                },
                t0,
            )
            .expect("audit")
        else {
            panic!("expected audit");
        };
        let serialized = serde_json::to_string(&entries).expect("json");
        assert!(!serialized.contains("SUPER-SECRET-PASSWORD"));
        assert!(!serialized.contains("TOP-SECRET-TOKEN"));
        assert!(entries.iter().any(|entry| entry.action == "agent:type"));
        assert!(entries.iter().any(|entry| entry.action == "agent:exec"));
    }

    #[test]
    fn priority_wait_queue_grants_human_before_automation() {
        let engine = Arc::new(BrokerEngine::new(
            FakeBackend::default().with_machine("dev", MachineState::Stopped),
        ));
        let Reply::Claimed { lease: initial } = engine
            .handle(Request::Claim {
                target: ClaimTarget::Machine { name: "dev".into() },
                owner: owner("holder", OwnerKind::Agent),
                policy: LeasePolicy::default(),
            })
            .expect("initial claim")
        else {
            panic!("expected claimed");
        };

        let e_auto = Arc::clone(&engine);
        let auto_thread = thread::spawn(move || {
            e_auto.handle(Request::Claim {
                target: ClaimTarget::Machine { name: "dev".into() },
                owner: owner("cron", OwnerKind::Automation),
                policy: LeasePolicy {
                    wait_seconds: 5,
                    ..LeasePolicy::default()
                },
            })
        });
        // Let the automation waiter enqueue first.
        thread::sleep(Duration::from_millis(40));

        let e_human = Arc::clone(&engine);
        let human_thread = thread::spawn(move || {
            e_human.handle(Request::Claim {
                target: ClaimTarget::Machine { name: "dev".into() },
                owner: owner("alice", OwnerKind::Human),
                policy: LeasePolicy {
                    wait_seconds: 5,
                    ..LeasePolicy::default()
                },
            })
        });
        thread::sleep(Duration::from_millis(40));

        // Releasing the initial lease should wake and grant the Human first.
        engine
            .handle(Request::Release {
                lease_id: initial.lease_id,
            })
            .expect("release");

        let Reply::Claimed { lease: human_lease } = human_thread
            .join()
            .expect("human join")
            .expect("human must acquire first")
        else {
            panic!("expected claimed");
        };
        assert_eq!(human_lease.owner.id, "alice");

        // Now release human lease so the waiting automation gets its turn.
        engine
            .handle(Request::Release {
                lease_id: human_lease.lease_id,
            })
            .expect("release human");

        let Reply::Claimed { lease: auto_lease } = auto_thread
            .join()
            .expect("auto join")
            .expect("automation acquires next")
        else {
            panic!("expected claimed");
        };
        assert_eq!(auto_lease.owner.id, "cron");
    }

    #[test]
    fn emergency_disconnect_preempts_agents_and_preserves_human_leases() {
        let engine = BrokerEngine::new(
            FakeBackend::default()
                .with_machine("vm-agent", MachineState::Running)
                .with_machine("vm-human", MachineState::Running),
        );
        let t0 = Instant::now();

        let Reply::Claimed { lease: agent_lease } = engine
            .handle_at(
                Request::Claim {
                    target: ClaimTarget::Machine {
                        name: "vm-agent".into(),
                    },
                    owner: owner("claude", OwnerKind::Agent),
                    policy: LeasePolicy::default(),
                },
                t0,
            )
            .expect("agent claim")
        else {
            panic!("expected claimed");
        };

        let Reply::Claimed { lease: human_lease } = engine
            .handle_at(
                Request::Claim {
                    target: ClaimTarget::Machine {
                        name: "vm-human".into(),
                    },
                    owner: owner("alice", OwnerKind::Human),
                    policy: LeasePolicy::default(),
                },
                t0,
            )
            .expect("human claim")
        else {
            panic!("expected claimed");
        };

        // Non-human caller is refused.
        let denied = engine
            .handle_at(
                Request::EmergencyDisconnect {
                    owner: owner("claude", OwnerKind::Agent),
                    reason: None,
                },
                t0,
            )
            .expect_err("agent disconnect refused");
        assert_eq!(denied.to_wire().0, ErrorCode::Unauthorized);

        // Human emergency disconnect preempts only the agent lease.
        let Reply::Disconnected { preempted } = engine
            .handle_at(
                Request::EmergencyDisconnect {
                    owner: owner("menubar", OwnerKind::Human),
                    reason: Some("kill switch".into()),
                },
                t0,
            )
            .expect("human emergency disconnect")
        else {
            panic!("expected disconnected");
        };
        assert_eq!(preempted, vec!["vm-agent".to_owned()]);

        // Agent receives typed Preempted on next call; human lease remains valid.
        let err = engine
            .handle_at(
                Request::Agent {
                    lease_id: agent_lease.lease_id,
                    request: AgentRequest::Hello,
                },
                t0,
            )
            .expect_err("preempted agent refused");
        assert_eq!(err.to_wire().0, ErrorCode::Preempted);

        engine
            .handle_at(
                Request::Renew {
                    lease_id: human_lease.lease_id,
                    ttl_seconds: Some(120),
                },
                t0,
            )
            .expect("human lease still valid");
    }

    #[test]
    fn emergency_disconnect_deletes_disposable_agent_clones() {
        let engine = BrokerEngine::new(FakeBackend::default().with_image("base"));
        let t0 = Instant::now();
        let Reply::Claimed { lease } = engine
            .handle_at(
                Request::Claim {
                    target: ClaimTarget::Image {
                        image: "base".into(),
                        name_prefix: Some("agent".into()),
                    },
                    owner: owner("claude", OwnerKind::Agent),
                    policy: LeasePolicy::disposable(60),
                },
                t0,
            )
            .expect("disposable claim")
        else {
            panic!("expected claimed");
        };
        let clone_name = lease.machine.clone();

        engine
            .handle_at(
                Request::EmergencyDisconnect {
                    owner: owner("menubar", OwnerKind::Human),
                    reason: Some("kill switch".into()),
                },
                t0,
            )
            .expect("emergency disconnect");

        let Reply::Machines { machines } = engine
            .handle_at(Request::ListMachines, t0)
            .expect("list machines")
        else {
            panic!("expected machines");
        };
        assert!(
            !machines.iter().any(|m| m.name == clone_name),
            "disposable clone {clone_name} must be deleted on EmergencyDisconnect"
        );
    }

    #[test]
    fn emergency_disconnect_preserves_user_vms_and_saved_images() {
        let engine = BrokerEngine::new(
            FakeBackend::default()
                .with_machine("user-mac", MachineState::Stopped)
                .with_image("golden-macos"),
        );
        let t0 = Instant::now();

        // Agent claims both a persistent user VM and a disposable clone of the image.
        let Reply::Claimed { lease: user_lease } = engine
            .handle_at(
                Request::Claim {
                    target: ClaimTarget::Machine {
                        name: "user-mac".into(),
                    },
                    owner: owner("claude", OwnerKind::Agent),
                    policy: LeasePolicy::default(),
                },
                t0,
            )
            .expect("claim user vm")
        else {
            panic!("expected claimed");
        };
        assert!(!user_lease.disposable);

        let Reply::Claimed { lease: clone_lease } = engine
            .handle_at(
                Request::Claim {
                    target: ClaimTarget::Image {
                        image: "golden-macos".into(),
                        name_prefix: Some("scratch".into()),
                    },
                    owner: owner("claude", OwnerKind::Agent),
                    policy: LeasePolicy::disposable(60),
                },
                t0,
            )
            .expect("claim disposable clone")
        else {
            panic!("expected claimed");
        };
        assert!(clone_lease.disposable);

        let Reply::Disconnected { preempted } = engine
            .handle_at(
                Request::EmergencyDisconnect {
                    owner: owner("sheprd-ui", OwnerKind::Human),
                    reason: Some("safety stop".into()),
                },
                t0,
            )
            .expect("emergency disconnect")
        else {
            panic!("expected disconnected");
        };
        assert_eq!(preempted.len(), 2);

        let Reply::Status {
            machines, images, ..
        } = engine
            .handle_at(Request::Status, t0)
            .expect("status after disconnect")
        else {
            panic!("expected status");
        };
        assert!(
            machines.iter().any(|m| m.name == "user-mac"),
            "user VM must never be deleted by EmergencyDisconnect"
        );
        assert!(
            !machines.iter().any(|m| m.name == clone_lease.machine),
            "disposable clone must be deleted by EmergencyDisconnect"
        );
        assert!(
            images.iter().any(|img| img.name == "golden-macos"),
            "golden images must never be deleted by EmergencyDisconnect"
        );
    }
}
