#[allow(clippy::expect_used)]
mod suite {
    use super::super::*;
    use crate::backend::{Backend, BackendMachine};
    use serde_json::json;
    use sheprd_machine_broker_client::{
        Client,
        protocol::{
            CapacityInfo, ClaimTarget, ErrorCode, GuestOs, ImageInfo, LeasePolicy, MachineState,
            Owner, OwnerKind, PROTOCOL_VERSION,
        },
    };
    use sheprd_machine_host::Name;
    use sheprd_machine_protocol::Request as AgentRequest;
    use std::{
        collections::BTreeMap,
        os::unix::fs::PermissionsExt,
        sync::{Arc, Mutex},
    };

    #[derive(Clone, Default)]
    struct TestBackend {
        inner: Arc<Mutex<TestState>>,
    }

    struct TestState {
        machines: BTreeMap<String, BackendMachine>,
        images: BTreeMap<String, ImageInfo>,
    }

    impl Default for TestState {
        fn default() -> Self {
            let mut machines = BTreeMap::new();
            machines.insert(
                "work".into(),
                BackendMachine {
                    name: "work".into(),
                    guest_os: GuestOs::Macos,
                    state: MachineState::Stopped,
                    saved: false,
                    ready: true,
                    disk_bytes: 1024,
                },
            );
            let mut images = BTreeMap::new();
            images.insert(
                "macos-base".into(),
                ImageInfo {
                    name: "macos-base".into(),
                    guest_os: GuestOs::Macos,
                    disk_bytes: 4096,
                },
            );
            Self { machines, images }
        }
    }

    impl Backend for TestBackend {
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
            let in_use = self
                .inner
                .lock()
                .expect("lock")
                .machines
                .values()
                .filter(|machine| machine.state.is_live())
                .count() as u32;
            Ok(CapacityInfo::new(in_use, 0, 2))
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
            self.inner
                .lock()
                .expect("lock")
                .machines
                .remove(name.as_str());
            Ok(())
        }

        fn save_image(&self, _machine: &Name, image: &Name) -> Result<ImageInfo> {
            let info = ImageInfo {
                name: image.as_str().to_owned(),
                guest_os: GuestOs::Macos,
                disk_bytes: 2048,
            };
            self.inner
                .lock()
                .expect("lock")
                .images
                .insert(info.name.clone(), info.clone());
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

        fn agent_request(&self, _name: &Name, request: &AgentRequest) -> Result<serde_json::Value> {
            Ok(match request {
                AgentRequest::Exec { .. } => json!({
                    "ok": true,
                    "status": 0,
                    "stdout": "hello from guest\n",
                    "stderr": "",
                    "truncated": false,
                    "timed_out": false
                }),
                _ => json!({ "ok": true }),
            })
        }
    }

    #[test]
    fn client_round_trip_lifecycle_preemption_and_disposable_guard() {
        let dir = tempfile::tempdir().expect("tempdir");
        let socket_path = dir.path().join("broker.sock");
        let engine = Arc::new(BrokerEngine::new(TestBackend::default()));
        let server = serve_on(&socket_path, Arc::clone(&engine)).expect("serve");

        // Verify socket permissions are strictly 0600.
        let mode = std::fs::metadata(&socket_path)
            .expect("metadata")
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(mode, 0o600);

        // Second server on the same live socket must fail cleanly with SocketInUse.
        let dup = serve_on(&socket_path, Arc::clone(&engine));
        assert!(matches!(dup, Err(Error::SocketInUse { .. })));

        // Connect Moltis agent client.
        let mut agent = Client::connect(&socket_path).expect("connect agent");
        let agent_owner = Owner::new("moltis-1", "Moltis", OwnerKind::Agent).expect("owner");
        let (proto, _ver, _boot) = agent.hello(agent_owner.clone()).expect("hello");
        assert_eq!(proto, PROTOCOL_VERSION);

        let lease = agent
            .claim(
                ClaimTarget::Machine {
                    name: "work".into(),
                },
                agent_owner,
                LeasePolicy::default(),
            )
            .expect("claim work");
        let started = agent.start(&lease.lease_id).expect("start");
        assert_eq!(started.state, MachineState::Running);

        let exec = agent
            .agent_exec(
                &lease.lease_id,
                vec!["echo".into(), "hi".into()],
                None,
                5_000,
            )
            .expect("exec");
        assert_eq!(exec.stdout, "hello from guest\n");

        // Human connects from menu bar and takes over.
        let mut human = Client::connect(&socket_path).expect("connect human");
        let human_owner = Owner::new("menubar", "Menu Bar", OwnerKind::Human).expect("owner");
        let human_lease = human
            .take_over("work", human_owner, Some(60))
            .expect("take_over");

        // Displaced agent gets typed Preempted error.
        let err = agent
            .agent_type(&lease.lease_id, "oops")
            .expect_err("must be preempted");
        assert!(err.is_preempted());
        assert_eq!(err.broker_code(), Some(ErrorCode::Preempted));

        // Human stops and releases.
        human.stop(&human_lease.lease_id, false).expect("stop");
        human.release(&human_lease.lease_id).expect("release");

        // Disposable clone via LeaseGuard cleans up automatically on drop.
        {
            let guard = agent
                .claim_guard(
                    ClaimTarget::Image {
                        image: "macos-base".into(),
                        name_prefix: Some("moltis".into()),
                    },
                    Owner::new("moltis-2", "Moltis", OwnerKind::Agent).expect("owner"),
                    LeasePolicy::disposable(60),
                )
                .expect("claim disposable");
            let info = guard.info().expect("info");
            assert!(info.disposable);
            assert!(info.machine.starts_with("moltis-"));
        }
        let machines = human.list_machines().expect("list_machines");
        assert_eq!(machines.len(), 1);
        assert_eq!(machines[0].name, "work");

        server.shutdown();
        assert!(!socket_path.exists());
    }

    /// A client from before `paused` existed cannot read it, and gets what it
    /// got then.
    #[test]
    fn only_clients_that_know_paused_are_sent_it() {
        let dir = tempfile::tempdir().expect("tempdir");
        let socket_path = dir.path().join("broker.sock");
        let backend = TestBackend::default();
        let server = serve_on(&socket_path, Arc::new(BrokerEngine::new(backend))).expect("serve");
        let owner = Owner::new("agent", "Agent", OwnerKind::Agent).expect("owner");
        let mut old = Client::connect(&socket_path).expect("connect");
        let mut new = Client::connect(&socket_path).expect("connect");
        new.hello(owner.clone()).expect("hello");
        let target = ClaimTarget::Machine {
            name: "work".into(),
        };
        let lease = new
            .claim(target, owner, LeasePolicy::default())
            .expect("claim");

        new.pause_for_human(&lease.lease_id, "Sign in")
            .expect("pause");
        let code = |client: &mut Client| {
            client
                .agent_type(&lease.lease_id, "hi")
                .expect_err("refused")
                .broker_code()
        };
        assert_eq!(code(&mut new), Some(ErrorCode::Paused));
        assert_eq!(code(&mut old), Some(ErrorCode::Unauthorized));

        let mut person = Client::connect(&socket_path).expect("connect");
        let human = Owner::new("person", "Person", OwnerKind::Human).expect("owner");
        let held = person
            .take_over_parking("work", human, None)
            .expect("take over");
        assert_eq!(code(&mut new), Some(ErrorCode::Paused));
        assert_eq!(code(&mut old), Some(ErrorCode::Preempted));
        let (machine, agent) = person.hand_back(&held.lease_id).expect("hand back");
        assert_eq!((machine.as_str(), agent.id.as_str()), ("work", "agent"));
        server.shutdown();
    }

    #[test]
    fn custom_socket_in_existing_directory_preserves_parent_permissions() {
        let dir = tempfile::tempdir().expect("tempdir");
        std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o755))
            .expect("set 0755");
        let socket_path = dir.path().join("custom.sock");
        let engine = Arc::new(BrokerEngine::new(TestBackend::default()));
        let server = serve_on(&socket_path, engine).expect("serve in existing 0755 dir");

        let parent_mode = std::fs::metadata(dir.path())
            .expect("parent meta")
            .permissions()
            .mode()
            & 0o777;
        let sock_mode = std::fs::metadata(&socket_path)
            .expect("sock meta")
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(parent_mode, 0o755);
        assert_eq!(sock_mode, 0o600);
        server.shutdown();

        // Group-writable directory without sticky bit must be refused.
        let shared = tempfile::tempdir().expect("tempdir");
        std::fs::set_permissions(shared.path(), std::fs::Permissions::from_mode(0o775))
            .expect("set 0775");
        let unsafe_sock = shared.path().join("unsafe.sock");
        let refused = serve_on(
            &unsafe_sock,
            Arc::new(BrokerEngine::new(TestBackend::default())),
        );
        assert!(matches!(refused, Err(Error::InvalidRequest(_))));
    }
}
