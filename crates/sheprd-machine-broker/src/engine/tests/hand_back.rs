//! A person taking a machine over while its agent waits, and handing it back.
#![allow(clippy::expect_used, clippy::panic)]

use super::suite::FakeBackend;
use crate::{Backend, BrokerEngine, Result};
use sheprd_machine_broker_client::protocol::{
    ClaimTarget, ErrorCode, LeaseId, LeaseInfo, LeasePolicy, MachineInfo, MachineState, Owner,
    OwnerKind, Reply, Request,
};
use sheprd_machine_protocol::Request as AgentRequest;
use std::{
    sync::{Arc, Mutex, mpsc},
    thread,
    time::{Duration, Instant},
};

type Engine = BrokerEngine<FakeBackend>;

const AGENT_TTL: u64 = 60;

fn engine() -> Engine {
    BrokerEngine::new(
        FakeBackend::default()
            .with_machine("dev", MachineState::Running)
            .with_image("base"),
    )
}

fn owner(id: &str, kind: OwnerKind) -> Owner {
    Owner::new(id, id, kind).expect("owner")
}

fn at(start: Instant, seconds: u64) -> Instant {
    start + Duration::from_secs(seconds)
}

fn claim(engine: &Engine, target: ClaimTarget, disposable: bool, now: Instant) -> LeaseInfo {
    let request = Request::Claim {
        target,
        owner: owner("claude", OwnerKind::Agent),
        policy: LeasePolicy {
            ttl_seconds: AGENT_TTL,
            disposable,
            ..LeasePolicy::default()
        },
    };
    match engine.handle_at(request, now).expect("claim") {
        Reply::Claimed { lease } => lease,
        other => panic!("expected claimed, got {other:?}"),
    }
}

fn claim_dev(engine: &Engine, now: Instant) -> LeaseId {
    claim(
        engine,
        ClaimTarget::Machine { name: "dev".into() },
        false,
        now,
    )
    .lease_id
}

fn take_over(
    engine: &Engine,
    machine: &str,
    who: &str,
    keep_driver: bool,
    now: Instant,
) -> LeaseId {
    let request = Request::TakeOver {
        machine: machine.into(),
        owner: owner(who, OwnerKind::Human),
        ttl_seconds: Some(300),
        keep_machine: false,
        keep_driver,
    };
    match engine.handle_at(request, now).expect("take over") {
        Reply::Claimed { lease } => lease.lease_id,
        other => panic!("expected claimed, got {other:?}"),
    }
}

fn hand_back(engine: &Engine, lease_id: &LeaseId, now: Instant) -> Result<Reply> {
    engine.handle_at(
        Request::HandBack {
            lease_id: lease_id.clone(),
        },
        now,
    )
}

fn renew(engine: &Engine, lease_id: &LeaseId, now: Instant) -> Result<Reply> {
    engine.handle_at(
        Request::Renew {
            lease_id: lease_id.clone(),
            ttl_seconds: None,
        },
        now,
    )
}

/// The refusal a lease's click gets, or `None` when it works.
fn click(engine: &Engine, lease_id: &LeaseId, now: Instant) -> Option<ErrorCode> {
    let request = Request::Agent {
        lease_id: lease_id.clone(),
        request: AgentRequest::Hello,
    };
    engine
        .handle_at(request, now)
        .err()
        .map(|error| error.to_wire().0)
}

fn machine(engine: &Engine, name: &str, now: Instant) -> Option<MachineInfo> {
    match engine.handle_at(Request::Status, now).expect("status") {
        Reply::Status { machines, .. } => machines.into_iter().find(|item| item.name == name),
        other => panic!("expected status, got {other:?}"),
    }
}

fn driver(engine: &Engine, now: Instant) -> Option<String> {
    machine(engine, "dev", now)?
        .driver
        .map(|lease| lease.owner.id)
}

fn waiting(engine: &Engine, now: Instant) -> Option<String> {
    machine(engine, "dev", now)?
        .parked
        .map(|lease| lease.owner.id)
}

#[test]
fn the_agent_waits_and_resumes_under_the_same_lease() {
    let (engine, t0) = (engine(), Instant::now());
    let agent = claim_dev(&engine, t0);
    let person = take_over(&engine, "dev", "alex", true, at(t0, 1));

    assert_eq!(click(&engine, &agent, at(t0, 2)), Some(ErrorCode::Paused));
    assert_eq!(driver(&engine, at(t0, 2)).as_deref(), Some("alex"));
    assert_eq!(waiting(&engine, at(t0, 2)).as_deref(), Some("claude"));

    let Reply::HandedBack { machine, owner } =
        hand_back(&engine, &person, at(t0, 50)).expect("hand back")
    else {
        panic!("expected handed back");
    };
    assert_eq!((machine.as_str(), owner.id.as_str()), ("dev", "claude"));

    // A fresh lifetime: past the end of the one it had before.
    assert_eq!(driver(&engine, at(t0, 100)).as_deref(), Some("claude"));
    assert_eq!(waiting(&engine, at(t0, 100)), None);
    assert_eq!(click(&engine, &agent, at(t0, 100)), None);
    assert_eq!(
        click(&engine, &person, at(t0, 101)),
        Some(ErrorCode::LeaseExpired)
    );
}

/// What precedes a person's every key: right at once after the machine changes
/// hands, and neither prolonging the lease nor recorded.
#[test]
fn checking_a_lease_tells_who_drives_now_and_changes_nothing() {
    let (engine, t0) = (engine(), Instant::now());
    let check = |lease: &LeaseId, now| {
        let request = Request::CheckLease {
            lease_id: lease.clone(),
        };
        match engine.handle_at(request, now) {
            Ok(Reply::Holds { lease }) => Ok(lease.machine),
            Ok(other) => panic!("expected holds, got {other:?}"),
            Err(error) => Err(error.to_wire().0),
        }
    };
    let agent = claim_dev(&engine, t0);
    assert_eq!(check(&agent, at(t0, 50)).as_deref(), Ok("dev"));
    assert_eq!(check(&agent, at(t0, 61)), Err(ErrorCode::LeaseExpired));

    let agent = claim_dev(&engine, at(t0, 62));
    let first = take_over(&engine, "dev", "alex", true, at(t0, 63));
    assert_eq!(check(&agent, at(t0, 63)), Err(ErrorCode::Paused));
    assert_eq!(check(&first, at(t0, 63)).as_deref(), Ok("dev"));
    let second = take_over(&engine, "dev", "sam", true, at(t0, 64));
    assert_eq!(check(&first, at(t0, 64)), Err(ErrorCode::Preempted));
    assert_eq!(check(&second, at(t0, 64)).as_deref(), Ok("dev"));
}

#[test]
fn without_keep_driver_the_agent_loses_the_machine_as_before() {
    let (engine, t0) = (engine(), Instant::now());
    let agent = claim_dev(&engine, t0);
    let person = take_over(&engine, "dev", "alex", false, t0);
    assert_eq!(click(&engine, &agent, t0), Some(ErrorCode::Preempted));
    assert_eq!(waiting(&engine, t0), None);

    // Nobody to hand it to: the person keeps the machine.
    let refused = hand_back(&engine, &person, t0).expect_err("no agent waits");
    assert_eq!(refused.to_wire().0, ErrorCode::NotFound);
    assert_eq!(click(&engine, &person, t0), None);
}

#[test]
fn renewing_keeps_the_place_and_silence_loses_it() {
    let (engine, t0) = (engine(), Instant::now());
    let agent = claim_dev(&engine, t0);
    let person = take_over(&engine, "dev", "alex", true, t0);

    let Reply::Renewed { lease } = renew(&engine, &agent, at(t0, 50)).expect("renew") else {
        panic!("expected renewed");
    };
    assert!(
        lease
            .paused_for_human
            .expect("still waiting")
            .contains("alex")
    );
    // A refused call counts as a sign of life too.
    assert_eq!(click(&engine, &agent, at(t0, 100)), Some(ErrorCode::Paused));
    assert_eq!(waiting(&engine, at(t0, 159)).as_deref(), Some("claude"));

    assert_eq!(waiting(&engine, at(t0, 161)), None);
    assert_eq!(driver(&engine, at(t0, 161)).as_deref(), Some("alex"));
    let gone = renew(&engine, &agent, at(t0, 161)).expect_err("expired");
    assert_eq!(gone.to_wire().0, ErrorCode::LeaseExpired);
    assert!(hand_back(&engine, &person, at(t0, 162)).is_err());
}

#[test]
fn a_person_who_lapses_or_releases_returns_the_machine() {
    let (engine, t0) = (engine(), Instant::now());
    let agent = claim_dev(&engine, t0);
    take_over(&engine, "dev", "alex", true, t0);
    for seconds in [50, 100, 150, 200, 250, 299] {
        renew(&engine, &agent, at(t0, seconds)).expect("renew");
    }
    assert_eq!(driver(&engine, at(t0, 301)).as_deref(), Some("claude"));
    assert_eq!(click(&engine, &agent, at(t0, 302)), None);

    let person = take_over(&engine, "dev", "alex", true, at(t0, 303));
    engine
        .handle_at(Request::Release { lease_id: person }, at(t0, 304))
        .expect("release");
    assert_eq!(driver(&engine, at(t0, 305)).as_deref(), Some("claude"));
}

#[test]
fn the_agent_may_leave_while_it_waits() {
    let (engine, t0) = (engine(), Instant::now());
    let agent = claim_dev(&engine, t0);
    let person = take_over(&engine, "dev", "alex", true, t0);
    engine
        .handle_at(Request::Release { lease_id: agent }, t0)
        .expect("the agent releases");
    assert_eq!(driver(&engine, t0).as_deref(), Some("alex"));
    assert_eq!(waiting(&engine, t0), None);
    engine
        .handle_at(Request::Release { lease_id: person }, t0)
        .expect("release");
    assert_eq!(driver(&engine, t0), None);
}

#[test]
fn a_second_person_takes_the_machine_and_the_agent_still_waits() {
    let (engine, t0) = (engine(), Instant::now());
    let agent = claim_dev(&engine, t0);
    let first = take_over(&engine, "dev", "alex", true, t0);
    let second = take_over(&engine, "dev", "alex", true, t0);
    assert_eq!(click(&engine, &first, t0), Some(ErrorCode::Preempted));
    assert_eq!(waiting(&engine, t0).as_deref(), Some("claude"));
    hand_back(&engine, &second, t0).expect("hand back");
    assert_eq!(click(&engine, &agent, t0), None);

    // Taking it for good ends the wait.
    take_over(&engine, "dev", "alex", true, t0);
    take_over(&engine, "dev", "alex", false, t0);
    assert_eq!(click(&engine, &agent, t0), Some(ErrorCode::Preempted));
    assert_eq!(waiting(&engine, t0), None);
}

#[test]
fn disconnecting_every_agent_ends_the_wait_and_leaves_the_person() {
    let (engine, t0) = (engine(), Instant::now());
    let agent = claim_dev(&engine, t0);
    let person = take_over(&engine, "dev", "alex", true, t0);
    let reply = engine
        .handle_at(
            Request::EmergencyDisconnect {
                owner: owner("alex", OwnerKind::Human),
                reason: None,
            },
            t0,
        )
        .expect("disconnect");
    let expected = Reply::Disconnected {
        preempted: vec!["dev".into()],
    };
    assert_eq!(reply, expected);
    assert_eq!(click(&engine, &agent, t0), Some(ErrorCode::Preempted));
    assert_eq!(click(&engine, &person, t0), None);
}

#[test]
fn a_temporary_clone_outlives_the_person_but_not_the_agent() {
    let (engine, t0) = (engine(), Instant::now());
    let image = || ClaimTarget::Image {
        image: "base".into(),
        name_prefix: None,
    };
    let clone = claim(&engine, image(), true, t0);
    let person = take_over(&engine, &clone.machine, "alex", true, t0);
    hand_back(&engine, &person, t0).expect("hand back");
    assert!(machine(&engine, &clone.machine, t0).is_some());
    engine
        .handle_at(
            Request::Release {
                lease_id: clone.lease_id,
            },
            t0,
        )
        .expect("release");
    assert!(machine(&engine, &clone.machine, t0).is_none());

    // The agent expires first: the person keeps the clone until they finish.
    let clone = claim(&engine, image(), true, t0);
    let person = take_over(&engine, &clone.machine, "alex", true, t0);
    assert!(machine(&engine, &clone.machine, at(t0, AGENT_TTL + 1)).is_some());
    engine
        .handle_at(Request::Release { lease_id: person }, at(t0, AGENT_TTL + 2))
        .expect("release");
    assert!(machine(&engine, &clone.machine, at(t0, AGENT_TTL + 3)).is_none());
}

#[test]
fn an_agent_that_asked_for_a_person_carries_on_afterwards() {
    let (engine, t0) = (engine(), Instant::now());
    let agent = claim_dev(&engine, t0);
    engine
        .handle_at(
            Request::PauseForHuman {
                lease_id: agent.clone(),
                reason: "Sign in".into(),
            },
            t0,
        )
        .expect("pause");
    assert_eq!(click(&engine, &agent, t0), Some(ErrorCode::Paused));
    let person = take_over(&engine, "dev", "alex", true, t0);
    hand_back(&engine, &person, t0).expect("hand back");
    assert_eq!(click(&engine, &agent, t0), None);
}

#[test]
fn only_the_person_can_hand_back() {
    let (engine, t0) = (engine(), Instant::now());
    let agent = claim_dev(&engine, t0);
    take_over(&engine, "dev", "alex", true, t0);
    let refused = hand_back(&engine, &agent, t0).expect_err("the agent may not");
    assert_eq!(refused.to_wire().0, ErrorCode::Paused);
    assert_eq!(driver(&engine, t0).as_deref(), Some("alex"));
}

/// A guest command that runs until the test lets it finish.
struct Blocking {
    inner: FakeBackend,
    started: mpsc::SyncSender<()>,
    finish: Mutex<mpsc::Receiver<()>>,
}

impl Backend for Blocking {
    fn list_machines(&self) -> Result<Vec<crate::backend::BackendMachine>> {
        self.inner.list_machines()
    }
    fn list_images(&self) -> Result<Vec<sheprd_machine_broker_client::protocol::ImageInfo>> {
        self.inner.list_images()
    }
    fn capacity(&self) -> Result<sheprd_machine_broker_client::protocol::CapacityInfo> {
        self.inner.capacity()
    }
    fn create_from_image(
        &self,
        name: &sheprd_machine_host::Name,
        image: &sheprd_machine_host::Name,
    ) -> Result<()> {
        self.inner.create_from_image(name, image)
    }
    fn fork_machine(
        &self,
        source: &sheprd_machine_host::Name,
        name: &sheprd_machine_host::Name,
    ) -> Result<()> {
        self.inner.fork_machine(source, name)
    }
    fn delete_machine(&self, name: &sheprd_machine_host::Name) -> Result<()> {
        self.inner.delete_machine(name)
    }
    fn save_image(
        &self,
        machine: &sheprd_machine_host::Name,
        image: &sheprd_machine_host::Name,
    ) -> Result<sheprd_machine_broker_client::protocol::ImageInfo> {
        self.inner.save_image(machine, image)
    }
    fn start(&self, name: &sheprd_machine_host::Name) -> Result<MachineState> {
        self.inner.start(name)
    }
    fn suspend(&self, name: &sheprd_machine_host::Name) -> Result<MachineState> {
        self.inner.suspend(name)
    }
    fn stop(&self, name: &sheprd_machine_host::Name, force: bool) -> Result<MachineState> {
        self.inner.stop(name, force)
    }
    fn agent_request(
        &self,
        name: &sheprd_machine_host::Name,
        request: &AgentRequest,
    ) -> Result<serde_json::Value> {
        if matches!(request, AgentRequest::Exec { .. }) {
            self.started.send(()).expect("test waits");
            self.finish.lock().expect("lock").recv().expect("test ends");
        }
        self.inner.agent_request(name, request)
    }
}

#[test]
fn taking_over_does_not_wait_for_or_break_a_running_command() {
    let (started, running) = mpsc::sync_channel(1);
    let (done, finish) = mpsc::channel();
    let engine = Arc::new(BrokerEngine::new(Blocking {
        inner: FakeBackend::default().with_machine("dev", MachineState::Running),
        started,
        finish: Mutex::new(finish),
    }));
    let request = Request::Claim {
        target: ClaimTarget::Machine { name: "dev".into() },
        owner: owner("claude", OwnerKind::Agent),
        policy: LeasePolicy::default(),
    };
    let Reply::Claimed { lease } = engine.handle(request).expect("claim") else {
        panic!("expected claimed");
    };
    let exec = Request::Agent {
        lease_id: lease.lease_id.clone(),
        request: AgentRequest::Exec {
            argv: vec!["sleep".into()],
            cwd: None,
            timeout_ms: 60_000,
        },
    };
    let worker = {
        let engine = Arc::clone(&engine);
        thread::spawn(move || engine.handle(exec))
    };
    running
        .recv_timeout(Duration::from_secs(5))
        .expect("the command starts");

    let Reply::Claimed { lease: person } = engine
        .handle(Request::TakeOver {
            machine: "dev".into(),
            owner: owner("alex", OwnerKind::Human),
            ttl_seconds: None,
            keep_machine: false,
            keep_driver: true,
        })
        .expect("take over while it runs")
    else {
        panic!("expected claimed");
    };
    done.send(()).expect("the command ends");
    worker.join().expect("thread").expect("its answer arrives");
    engine
        .handle(Request::HandBack {
            lease_id: person.lease_id,
        })
        .expect("hand back");
    engine
        .handle(Request::Agent {
            lease_id: lease.lease_id,
            request: AgentRequest::Hello,
        })
        .expect("the agent drives again");
}
