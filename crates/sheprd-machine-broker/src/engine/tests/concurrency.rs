//! Regression tests for lease races, network policy enforcement, cleanup
//! retries, capacity reservations, and priority queue fairness.

#[allow(clippy::expect_used)]
mod suite {
    use crate::{
        BrokerEngine, Error, Result,
        backend::{Backend, BackendMachine},
    };
    use serde_json::json;
    use sheprd_machine_broker_client::protocol::{
        CapacityInfo, ClaimTarget, ErrorCode, GuestOs, ImageInfo, LeasePolicy, MachineState,
        NetworkPolicy, Owner, OwnerKind, Reply, Request,
    };
    use sheprd_machine_host::Name;
    use sheprd_machine_protocol::Request as AgentRequest;
    use std::{
        collections::BTreeMap,
        sync::{
            Arc, Barrier, Mutex,
            atomic::{AtomicBool, Ordering},
        },
        thread,
        time::{Duration, Instant},
    };

    #[derive(Clone, Default)]
    struct RaceBackend {
        inner: Arc<Mutex<RaceState>>,
        fail_delete_once: Arc<AtomicBool>,
        slow_start_barrier: Option<Arc<Barrier>>,
        /// While set, a start waits before its machine runs.
        hold_start: Arc<AtomicBool>,
        /// Set, the next capacity read ends `hold_start` and answers with what
        /// it read before the held machine ran.
        stale_capacity_once: Arc<AtomicBool>,
        slow_agent_delay: Option<Duration>,
        slow_fork_delay: Option<Duration>,
    }

    struct RaceState {
        machines: BTreeMap<String, BackendMachine>,
        images: BTreeMap<String, ImageInfo>,
        limit: u32,
        starts: u32,
        last_exec_timeout_ms: Option<u64>,
    }

    impl Default for RaceState {
        fn default() -> Self {
            Self {
                machines: BTreeMap::new(),
                images: BTreeMap::new(),
                limit: 2,
                starts: 0,
                last_exec_timeout_ms: None,
            }
        }
    }

    impl RaceBackend {
        fn with_machine(self, name: &str, state: MachineState) -> Self {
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

        fn with_image(self, name: &str) -> Self {
            self.inner.lock().expect("lock").images.insert(
                name.to_owned(),
                ImageInfo {
                    name: name.to_owned(),
                    guest_os: GuestOs::Macos,
                    disk_bytes: 2048,
                },
            );
            self
        }

        fn with_limit(self, limit: u32) -> Self {
            self.inner.lock().expect("lock").limit = limit;
            self
        }
    }

    impl Backend for RaceBackend {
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
            let read = CapacityInfo::new(in_use, 0, state.limit);
            drop(state);
            if self.stale_capacity_once.swap(false, Ordering::SeqCst) {
                self.hold_start.store(false, Ordering::SeqCst);
                while !self
                    .list_machines()?
                    .iter()
                    .any(|machine| machine.state.is_live())
                {
                    thread::yield_now();
                }
                // Long enough for the started machine's slot to be given up,
                // were it not kept until this check is over.
                thread::sleep(Duration::from_millis(100));
            }
            Ok(read)
        }

        fn create_from_image(&self, name: &Name, _image: &Name) -> Result<()> {
            self.inner.lock().expect("lock").machines.insert(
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

        fn fork_machine(&self, _source: &Name, name: &Name) -> Result<()> {
            if let Some(delay) = self.slow_fork_delay {
                thread::sleep(delay);
            }
            self.inner.lock().expect("lock").machines.insert(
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

        fn delete_machine(&self, name: &Name) -> Result<()> {
            if self.fail_delete_once.load(Ordering::SeqCst) {
                return Err(Error::Io(std::io::Error::other("simulated disk busy")));
            }
            self.inner
                .lock()
                .expect("lock")
                .machines
                .remove(name.as_str());
            Ok(())
        }

        fn save_image(&self, _machine: &Name, image: &Name) -> Result<ImageInfo> {
            Ok(ImageInfo {
                name: image.as_str().to_owned(),
                guest_os: GuestOs::Macos,
                disk_bytes: 2048,
            })
        }

        fn start(&self, name: &Name) -> Result<MachineState> {
            if let Some(barrier) = &self.slow_start_barrier {
                barrier.wait();
            }
            while self.hold_start.load(Ordering::SeqCst) {
                thread::yield_now();
            }
            let mut state = self.inner.lock().expect("lock");
            state.starts += 1;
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

        fn agent_request(&self, _name: &Name, request: &AgentRequest) -> Result<serde_json::Value> {
            if let AgentRequest::Exec { timeout_ms, .. } = request {
                self.inner.lock().expect("lock").last_exec_timeout_ms = Some(*timeout_ms);
            }
            if let Some(delay) = self.slow_agent_delay {
                thread::sleep(delay);
            }
            Ok(json!({ "ok": true }))
        }
    }

    fn owner(id: &str, kind: OwnerKind) -> Owner {
        Owner::new(id, id, kind).expect("valid owner")
    }

    #[test]
    fn unsupported_network_restrictions_are_refused() {
        let engine =
            BrokerEngine::new(RaceBackend::default().with_machine("dev", MachineState::Stopped));
        let isolated = engine
            .handle(Request::Claim {
                target: ClaimTarget::Machine { name: "dev".into() },
                owner: owner("moltis", OwnerKind::Agent),
                policy: LeasePolicy {
                    network: NetworkPolicy::Isolated,
                    ..LeasePolicy::default()
                },
            })
            .expect_err("isolated network must be rejected by NAT-only backend");
        assert_eq!(isolated.to_wire().0, ErrorCode::Unsupported);

        let allowlist = engine
            .handle(Request::Claim {
                target: ClaimTarget::Machine { name: "dev".into() },
                owner: owner("moltis", OwnerKind::Agent),
                policy: LeasePolicy {
                    network: NetworkPolicy::Allowlist {
                        domains: vec!["example.com".into()],
                    },
                    ..LeasePolicy::default()
                },
            })
            .expect_err("allowlist must be rejected by NAT-only backend");
        assert_eq!(allowlist.to_wire().0, ErrorCode::Unsupported);
    }

    #[test]
    fn failed_disposable_delete_blocks_reclaim_and_retries_on_reap() {
        let backend = RaceBackend::default().with_image("base");
        backend.fail_delete_once.store(true, Ordering::SeqCst);
        let engine = BrokerEngine::new(backend);
        let t0 = Instant::now();

        let Reply::Claimed { lease } = engine
            .handle_at(
                Request::Claim {
                    target: ClaimTarget::Image {
                        image: "base".into(),
                        name_prefix: Some("tmp".into()),
                    },
                    owner: owner("moltis", OwnerKind::Agent),
                    policy: LeasePolicy::disposable(30),
                },
                t0,
            )
            .expect("claim")
        else {
            panic!("expected claimed");
        };

        // Release fails on disk delete while disk is busy; machine stays on disk
        // yet MUST remain blocked from new claims.
        let _ = engine.handle_at(
            Request::Release {
                lease_id: lease.lease_id,
            },
            t0,
        );
        assert_eq!(engine.backend().list_machines().expect("list").len(), 1);
        let blocked = engine
            .handle_at(
                Request::Claim {
                    target: ClaimTarget::Machine {
                        name: lease.machine.clone(),
                    },
                    owner: owner("intruder", OwnerKind::Agent),
                    policy: LeasePolicy::default(),
                },
                t0,
            )
            .expect_err("pending-delete clone must not be claimable");
        assert_eq!(blocked.to_wire().0, ErrorCode::NotFound);

        // Once the disk clears, the next reap pass retries and deletes it.
        engine
            .backend()
            .fail_delete_once
            .store(false, Ordering::SeqCst);
        let deleted = engine.reap_expired(t0 + Duration::from_secs(1));
        assert_eq!(deleted, vec![lease.machine]);
        assert!(engine.backend().list_machines().expect("list").is_empty());
    }

    #[test]
    fn in_flight_agent_request_shields_disposable_lease_from_reaping() {
        let mut backend = RaceBackend::default().with_image("base");
        backend.slow_agent_delay = Some(Duration::from_millis(200));
        let engine = Arc::new(BrokerEngine::new(backend));

        let Reply::Claimed { lease } = engine
            .handle(Request::Claim {
                target: ClaimTarget::Image {
                    image: "base".into(),
                    name_prefix: Some("run".into()),
                },
                owner: owner("moltis", OwnerKind::Agent),
                policy: LeasePolicy::disposable(5),
            })
            .expect("claim")
        else {
            panic!("expected claimed");
        };
        engine
            .handle(Request::Start {
                lease_id: lease.lease_id.clone(),
            })
            .expect("start");

        let e_agent = Arc::clone(&engine);
        let lid = lease.lease_id.clone();
        let worker = thread::spawn(move || {
            e_agent.handle(Request::Agent {
                lease_id: lid,
                request: AgentRequest::Hello,
            })
        });

        // While the agent call is in flight, run reap far past the lease TTL.
        thread::sleep(Duration::from_millis(50));
        let reaped = engine.reap_expired(Instant::now() + Duration::from_secs(600));
        assert!(
            reaped.is_empty(),
            "in-flight operation must shield disposable VM from reaping"
        );

        worker.join().expect("join").expect("agent call succeeds");
    }

    #[test]
    fn concurrent_starts_cannot_exceed_last_capacity_slot() {
        let backend = RaceBackend::default()
            .with_machine("vm1", MachineState::Stopped)
            .with_machine("vm2", MachineState::Stopped)
            .with_limit(1);
        let engine = Arc::new(BrokerEngine::new(backend));

        let Reply::Claimed { lease: l1 } = engine
            .handle(Request::Claim {
                target: ClaimTarget::Machine { name: "vm1".into() },
                owner: owner("a1", OwnerKind::Agent),
                policy: LeasePolicy::default(),
            })
            .expect("claim 1")
        else {
            panic!("expected claimed");
        };
        let Reply::Claimed { lease: l2 } = engine
            .handle(Request::Claim {
                target: ClaimTarget::Machine { name: "vm2".into() },
                owner: owner("a2", OwnerKind::Agent),
                policy: LeasePolicy::default(),
            })
            .expect("claim 2")
        else {
            panic!("expected claimed");
        };

        let e1 = Arc::clone(&engine);
        let e2 = Arc::clone(&engine);
        let t1 = thread::spawn(move || {
            e1.handle(Request::Start {
                lease_id: l1.lease_id,
            })
        });
        let t2 = thread::spawn(move || {
            e2.handle(Request::Start {
                lease_id: l2.lease_id,
            })
        });

        let r1 = t1.join().expect("join 1");
        let r2 = t2.join().expect("join 2");
        let ok_count = usize::from(r1.is_ok()) + usize::from(r2.is_ok());
        assert_eq!(ok_count, 1, "at most one VM may start when limit is 1");
        let err = r1.err().or_else(|| r2.err()).expect("one must fail");
        assert_eq!(err.to_wire().0, ErrorCode::CapacityFull);
    }

    #[test]
    fn a_start_ending_while_capacity_is_read_still_counts() {
        let backend = RaceBackend::default()
            .with_machine("vm1", MachineState::Stopped)
            .with_machine("vm2", MachineState::Stopped)
            .with_limit(1);
        backend.hold_start.store(true, Ordering::SeqCst);
        let engine = Arc::new(BrokerEngine::new(backend));
        let claim = |name: &str| {
            let Reply::Claimed { lease } = engine
                .handle(Request::Claim {
                    target: ClaimTarget::Machine { name: name.into() },
                    owner: owner(name, OwnerKind::Agent),
                    policy: LeasePolicy::default(),
                })
                .expect("claim")
            else {
                panic!("expected claimed");
            };
            lease.lease_id
        };
        let (first, second) = (claim("vm1"), claim("vm2"));

        let starting = Arc::clone(&engine);
        let worker = thread::spawn(move || starting.handle(Request::Start { lease_id: first }));
        while !engine.lock_state().starting_machines.contains("vm1") {
            thread::yield_now();
        }
        // The second start reads a free slot just before the first one runs.
        engine
            .backend()
            .stale_capacity_once
            .store(true, Ordering::SeqCst);
        let refused = engine
            .handle(Request::Start { lease_id: second })
            .expect_err("the first machine holds the only slot");
        assert_eq!(refused.to_wire().0, ErrorCode::CapacityFull);
        worker.join().expect("join").expect("the first start");
    }

    #[test]
    fn zero_wait_polling_automation_cannot_bypass_waiting_human() {
        let engine = Arc::new(BrokerEngine::new(
            RaceBackend::default().with_machine("dev", MachineState::Stopped),
        ));
        let Reply::Claimed { lease: initial } = engine
            .handle(Request::Claim {
                target: ClaimTarget::Machine { name: "dev".into() },
                owner: owner("holder", OwnerKind::Agent),
                policy: LeasePolicy::default(),
            })
            .expect("initial")
        else {
            panic!("expected claimed");
        };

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

        // Zero-wait automation polling while a human is queued must be refused.
        let poll = engine.handle(Request::Claim {
            target: ClaimTarget::Machine { name: "dev".into() },
            owner: owner("cron", OwnerKind::Automation),
            policy: LeasePolicy::default(),
        });
        assert!(matches!(poll, Err(Error::Busy(_))));

        engine
            .handle(Request::Release {
                lease_id: initial.lease_id,
            })
            .expect("release");
        let Reply::Claimed { lease: human_lease } =
            human_thread.join().expect("join").expect("human wins")
        else {
            panic!("expected claimed");
        };
        assert_eq!(human_lease.owner.id, "alice");
    }

    #[test]
    fn fork_reserves_destination_name_before_copy_finishes() {
        let mut backend = RaceBackend::default().with_machine("src", MachineState::Stopped);
        backend.slow_fork_delay = Some(Duration::from_millis(120));
        let engine = Arc::new(BrokerEngine::new(backend));

        let Reply::Claimed { lease } = engine
            .handle(Request::Claim {
                target: ClaimTarget::Machine { name: "src".into() },
                owner: owner("moltis", OwnerKind::Agent),
                policy: LeasePolicy::default(),
            })
            .expect("claim src")
        else {
            panic!("expected claimed");
        };

        let e_fork = Arc::clone(&engine);
        let fork_thread = thread::spawn(move || {
            e_fork.handle(Request::Fork {
                lease_id: lease.lease_id,
                name: "forked".into(),
                owner: owner("moltis-child", OwnerKind::Agent),
                ttl_seconds: Some(60),
            })
        });

        thread::sleep(Duration::from_millis(30));
        // Concurrent claim for "forked" while fork is in progress cannot steal it.
        let stolen = engine.handle(Request::Claim {
            target: ClaimTarget::Machine {
                name: "forked".into(),
            },
            owner: owner("thief", OwnerKind::Agent),
            policy: LeasePolicy::default(),
        });
        assert!(stolen.is_err());

        let Reply::Claimed { lease: forked } =
            fork_thread.join().expect("join").expect("fork succeeds")
        else {
            panic!("expected claimed");
        };
        assert_eq!(forked.machine, "forked");
        assert_eq!(forked.owner.id, "moltis-child");
    }

    #[test]
    fn wait_loop_prune_deletes_expired_disposable_clones() {
        let engine = Arc::new(BrokerEngine::new(
            RaceBackend::default()
                .with_machine("busy", MachineState::Stopped)
                .with_image("base"),
        ));

        let Reply::Claimed { lease: holder } = engine
            .handle(Request::Claim {
                target: ClaimTarget::Machine {
                    name: "busy".into(),
                },
                owner: owner("holder", OwnerKind::Agent),
                policy: LeasePolicy::default(),
            })
            .expect("claim busy")
        else {
            panic!("expected claimed");
        };

        // Create a disposable clone whose lease already expires right away.
        let past = Instant::now() - Duration::from_secs(60);
        let Reply::Claimed { lease: disposable } = engine
            .handle_at(
                Request::Claim {
                    target: ClaimTarget::Image {
                        image: "base".into(),
                        name_prefix: Some("ephem".into()),
                    },
                    owner: owner("temp", OwnerKind::Agent),
                    policy: LeasePolicy::disposable(5),
                },
                past,
            )
            .expect("claim disposable")
        else {
            panic!("expected claimed");
        };

        let e_wait = Arc::clone(&engine);
        let waiter = thread::spawn(move || {
            e_wait.handle(Request::Claim {
                target: ClaimTarget::Machine {
                    name: "busy".into(),
                },
                owner: owner("waiter", OwnerKind::Agent),
                policy: LeasePolicy {
                    wait_seconds: 2,
                    ..LeasePolicy::default()
                },
            })
        });
        thread::sleep(Duration::from_millis(50));
        engine
            .handle(Request::Release {
                lease_id: holder.lease_id,
            })
            .expect("release");
        waiter.join().expect("join").expect("waiter acquires");

        // The expired disposable clone must have been deleted, never orphaned.
        let names: Vec<String> = engine
            .backend()
            .list_machines()
            .expect("list")
            .into_iter()
            .map(|m| m.name)
            .collect();
        assert!(!names.contains(&disposable.machine));
    }

    #[test]
    fn invalid_name_prefix_does_not_strand_capacity_waiter() {
        let engine = BrokerEngine::new(RaceBackend::default().with_image("base"));

        let err = engine
            .handle(Request::Claim {
                target: ClaimTarget::Image {
                    image: "base".into(),
                    name_prefix: Some("bad name!".into()),
                },
                owner: owner("alice", OwnerKind::Human),
                policy: LeasePolicy {
                    wait_seconds: 60,
                    disposable: true,
                    ..LeasePolicy::default()
                },
            })
            .expect_err("invalid prefix must fail");
        assert_eq!(err.to_wire().0, ErrorCode::InvalidRequest);

        // Subsequent zero-wait image claim must NOT be blocked by a stale waiter.
        let Reply::Claimed { lease } = engine
            .handle(Request::Claim {
                target: ClaimTarget::Image {
                    image: "base".into(),
                    name_prefix: Some("valid".into()),
                },
                owner: owner("moltis", OwnerKind::Agent),
                policy: LeasePolicy::disposable(60),
            })
            .expect("image claim must succeed without orphaned waiter")
        else {
            panic!("expected claimed");
        };
        assert!(lease.machine.starts_with("valid-"));
    }

    #[test]
    fn long_exec_is_clamped_and_does_not_block_human_takeover() {
        let mut backend = RaceBackend::default().with_machine("dev", MachineState::Running);
        backend.slow_agent_delay = Some(Duration::from_millis(250));
        let engine = Arc::new(BrokerEngine::new(backend));

        let Reply::Claimed { lease } = engine
            .handle(Request::Claim {
                target: ClaimTarget::Machine { name: "dev".into() },
                owner: owner("moltis", OwnerKind::Agent),
                policy: LeasePolicy::default(),
            })
            .expect("claim")
        else {
            panic!("expected claimed");
        };

        let e_exec = Arc::clone(&engine);
        let lid = lease.lease_id.clone();
        let exec_thread = thread::spawn(move || {
            e_exec.handle(Request::Agent {
                lease_id: lid,
                request: AgentRequest::Exec {
                    argv: vec!["sleep".into(), "1".into()],
                    cwd: None,
                    timeout_ms: u64::MAX,
                },
            })
        });

        thread::sleep(Duration::from_millis(30));
        // Human takeover must complete immediately rather than waiting behind Exec.
        let started = Instant::now();
        let Reply::Claimed { lease: human_lease } = engine
            .handle(Request::TakeOver {
                machine: "dev".into(),
                owner: owner("menubar", OwnerKind::Human),
                ttl_seconds: Some(60),
                keep_machine: false,
                keep_driver: false,
            })
            .expect("takeover succeeds during exec")
        else {
            panic!("expected claimed");
        };
        assert!(
            started.elapsed() < Duration::from_millis(120),
            "human takeover blocked behind exec: {:?}",
            started.elapsed()
        );
        assert_eq!(human_lease.owner.kind, OwnerKind::Human);
        assert!(human_lease.expires_in_seconds >= 59);

        exec_thread.join().expect("join").expect("exec finished");
        let observed_timeout = engine
            .backend()
            .inner
            .lock()
            .expect("lock")
            .last_exec_timeout_ms
            .expect("exec recorded");
        assert!(observed_timeout <= sheprd_machine_broker_client::protocol::MAX_EXEC_TIMEOUT_MS);
    }

    #[test]
    fn watcher_capture_does_not_delay_driver_input() {
        let mut backend = RaceBackend::default().with_machine("dev", MachineState::Running);
        backend.slow_agent_delay = Some(Duration::from_millis(300));
        let engine = Arc::new(BrokerEngine::new(backend));

        let Reply::Claimed { lease: driver } = engine
            .handle(Request::Claim {
                target: ClaimTarget::Machine { name: "dev".into() },
                owner: owner("menubar", OwnerKind::Human),
                policy: LeasePolicy::default(),
            })
            .expect("claim")
        else {
            panic!("expected claimed");
        };
        let Reply::Watched { lease: watcher } = engine
            .handle(Request::Watch {
                machine: "dev".into(),
                owner: owner("viewer", OwnerKind::Human),
                ttl_seconds: Some(60),
            })
            .expect("watch")
        else {
            panic!("expected watched");
        };

        let e_capture = Arc::clone(&engine);
        let capture = thread::spawn(move || {
            e_capture.handle(Request::Agent {
                lease_id: watcher.lease_id,
                request: AgentRequest::Screenshot,
            })
        });
        thread::sleep(Duration::from_millis(30));

        // The click takes the backend's own 300 ms, not that plus the rest
        // of the screenshot.
        let started = Instant::now();
        engine
            .handle(Request::Agent {
                lease_id: driver.lease_id,
                request: AgentRequest::Click {
                    x: 1,
                    y: 1,
                    button: sheprd_machine_protocol::MachineButton::Left,
                    count: 1,
                },
            })
            .expect("click");
        assert!(
            started.elapsed() < Duration::from_millis(480),
            "click waited behind the capture: {:?}",
            started.elapsed()
        );
        capture.join().expect("join").expect("capture finished");
    }

    #[test]
    fn watcher_captures_cannot_hold_off_a_released_clone_deletion() {
        let mut backend = RaceBackend::default().with_image("base");
        backend.slow_agent_delay = Some(Duration::from_millis(200));
        let engine = Arc::new(BrokerEngine::new(backend));

        let Reply::Claimed { lease } = engine
            .handle(Request::Claim {
                target: ClaimTarget::Image {
                    image: "base".into(),
                    name_prefix: Some("run".into()),
                },
                owner: owner("moltis", OwnerKind::Agent),
                policy: LeasePolicy::disposable(60),
            })
            .expect("claim")
        else {
            panic!("expected claimed");
        };
        let machine = lease.machine.clone();
        let Reply::Watched { lease: watcher } = engine
            .handle(Request::Watch {
                machine: machine.clone(),
                owner: owner("viewer", OwnerKind::Human),
                ttl_seconds: Some(60),
            })
            .expect("watch")
        else {
            panic!("expected watched");
        };

        // A capture is in flight when the driver releases the clone.
        let e_capture = Arc::clone(&engine);
        let capture_lease = watcher.lease_id.clone();
        let capture = thread::spawn(move || {
            e_capture.handle(Request::Agent {
                lease_id: capture_lease,
                request: AgentRequest::Screenshot,
            })
        });
        thread::sleep(Duration::from_millis(30));
        engine
            .handle(Request::Release {
                lease_id: lease.lease_id,
            })
            .expect("release");

        // Later captures are refused instead of keeping the clone in flight.
        let refused = engine
            .handle(Request::Agent {
                lease_id: watcher.lease_id.clone(),
                request: AgentRequest::Screenshot,
            })
            .expect_err("capture of a clone queued for deletion");
        assert!(matches!(refused, Error::NotFound(_)), "{refused:?}");

        capture
            .join()
            .expect("join")
            .expect("first capture finished");
        let deleted = engine.reap_expired(Instant::now());
        assert_eq!(deleted, vec![machine.clone()]);
        assert!(
            !engine
                .backend()
                .inner
                .lock()
                .expect("lock")
                .machines
                .contains_key(&machine)
        );
    }

    #[test]
    fn preserving_human_takeover_prevents_disposable_reap_on_expiry_and_release() {
        let engine = BrokerEngine::new(RaceBackend::default().with_image("golden"));
        let t0 = Instant::now();

        let Reply::Claimed { lease: agent_lease } = engine
            .handle_at(
                Request::Claim {
                    target: ClaimTarget::Image {
                        image: "golden".into(),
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
        assert!(agent_lease.disposable);

        // Human takes over from Sheprd.app with keep_machine = true.
        let Reply::Claimed { lease: human_lease } = engine
            .handle_at(
                Request::TakeOver {
                    machine: agent_lease.machine.clone(),
                    owner: owner("sheprd-ui", OwnerKind::Human),
                    ttl_seconds: Some(30),
                    keep_machine: true,
                    keep_driver: false,
                },
                t0,
            )
            .expect("preserving human takeover")
        else {
            panic!("expected claimed");
        };
        assert!(
            !human_lease.disposable,
            "preserving takeover must clear disposable flag"
        );

        // Even after the human lease expires, the VM must NOT be reaped.
        let reaped = engine.reap_expired(t0 + Duration::from_secs(120));
        assert!(
            reaped.is_empty(),
            "preserved VM must never be reaped on expiry: {reaped:?}"
        );

        // Even a subsequent TakeOver(keep_machine=false) + Release must not delete it.
        let Reply::Claimed { lease: second } = engine
            .handle_at(
                Request::TakeOver {
                    machine: agent_lease.machine.clone(),
                    owner: owner("sheprd-ui", OwnerKind::Human),
                    ttl_seconds: Some(30),
                    keep_machine: false,
                    keep_driver: false,
                },
                t0 + Duration::from_secs(121),
            )
            .expect("second takeover")
        else {
            panic!("expected claimed");
        };
        assert!(!second.disposable);
        let Reply::Released { deleted, .. } = engine
            .handle_at(
                Request::Release {
                    lease_id: second.lease_id,
                },
                t0 + Duration::from_secs(122),
            )
            .expect("release")
        else {
            panic!("expected released");
        };
        assert!(!deleted, "preserved VM must never be deleted on release");
        let Reply::Machines { machines } = engine
            .handle_at(Request::ListMachines, t0 + Duration::from_secs(123))
            .expect("list")
        else {
            panic!("expected machines");
        };
        assert!(
            machines.iter().any(|m| m.name == agent_lease.machine),
            "preserved VM must still exist"
        );
    }
}
