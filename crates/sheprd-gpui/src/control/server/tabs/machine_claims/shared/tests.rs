#![allow(clippy::unwrap_used, clippy::panic)]

use super::*;
use crate::control::server::tabs::machine_claims::IDLE;
use sheprd_machine_broker::{
    Backend, BackendMachine, BrokerEngine, ServerHandle, server::serve_on,
};
use sheprd_machine_broker_client::protocol::{
    CapacityInfo, GuestOs, ImageInfo, MachineState, OwnerContext, Reply, Request,
};
use std::sync::Arc;

type Answer<T> = sheprd_machine_broker::Result<T>;

/// One machine, `dev`, that only ever gets claimed.
struct OneMachine;

fn unused<T>() -> Answer<T> {
    Err(sheprd_machine_broker::Error::Unsupported("test".into()))
}

impl Backend for OneMachine {
    fn list_machines(&self) -> Answer<Vec<BackendMachine>> {
        Ok(vec![BackendMachine {
            name: "dev".into(),
            guest_os: GuestOs::Macos,
            state: MachineState::Running,
            saved: false,
            ready: true,
            disk_bytes: 0,
        }])
    }
    fn list_images(&self) -> Answer<Vec<ImageInfo>> {
        Ok(Vec::new())
    }
    fn capacity(&self) -> Answer<CapacityInfo> {
        Ok(CapacityInfo::new(1, 0, 2))
    }
    fn create_from_image(&self, _: &Name, _: &Name) -> Answer<()> {
        unused()
    }
    fn fork_machine(&self, _: &Name, _: &Name) -> Answer<()> {
        unused()
    }
    fn delete_machine(&self, _: &Name) -> Answer<()> {
        unused()
    }
    fn save_image(&self, _: &Name, _: &Name) -> Answer<ImageInfo> {
        unused()
    }
    fn start(&self, _: &Name) -> Answer<MachineState> {
        unused()
    }
    fn suspend(&self, _: &Name) -> Answer<MachineState> {
        unused()
    }
    fn stop(&self, _: &Name, _: bool) -> Answer<MachineState> {
        unused()
    }
    fn agent_request(
        &self,
        _: &Name,
        _: &sheprd_machine_broker_client::agent::Request,
    ) -> Answer<serde_json::Value> {
        unused()
    }
}

struct Broker {
    engine: Arc<BrokerEngine<OneMachine>>,
    server: ServerHandle,
    socket: PathBuf,
}

fn broker(dir: &Path) -> Broker {
    let socket = dir.join("broker.sock");
    let engine = Arc::new(BrokerEngine::new(OneMachine));
    let server = serve_on(&socket, Arc::clone(&engine)).unwrap();
    Broker {
        engine,
        server,
        socket,
    }
}

impl Broker {
    fn call(&self, request: Request) -> Reply {
        self.engine.handle(request).unwrap()
    }

    fn driver(&self) -> Option<Owner> {
        match self.call(Request::ListMachines) {
            Reply::Machines { mut machines } => machines.remove(0).driver.map(|lease| lease.owner),
            other => panic!("expected machines, got {other:?}"),
        }
    }

    fn take_over(&self, keep_driver: bool) -> LeaseId {
        let request = Request::TakeOver {
            machine: "dev".into(),
            owner: Owner::new("vm-app", "Sheprd VM", OwnerKind::Human).unwrap(),
            ttl_seconds: None,
            keep_machine: false,
            keep_driver,
        };
        match self.call(request) {
            Reply::Claimed { lease } => lease.lease_id,
            other => panic!("expected claimed, got {other:?}"),
        }
    }
}

fn caller(terminal: &str) -> Caller {
    Caller {
        terminal_id: Some(terminal.into()),
        ..Caller::default()
    }
}

fn chat() -> Owner {
    Owner::new("sheprd:core:t1", "Claude", OwnerKind::Agent)
        .unwrap()
        .with_context(OwnerContext::new("forecast", Some("week-view".into())).ok())
}

/// Reserves `dev` for terminal `t1` here and at the broker, as `serve` does.
fn reserve(reservations: &mut Reservations, socket: &Path) -> Option<Response> {
    let done = reservations.change(&caller("t1"), "dev", false, Instant::now(), Ok(()));
    assert!(matches!(done, Response::Done { .. }), "{done:?}");
    let claimed = claim_at(socket, "dev", &chat());
    reservations.claimed(&caller("t1"), "dev", chat(), claimed)
}

/// One round of the loop.
fn keep(reservations: &mut Reservations, socket: &Path) {
    for news in run(socket, reservations.errands(Instant::now())) {
        reservations.settle(news);
    }
}

fn check(reservations: &mut Reservations, terminal: &str) -> Option<String> {
    match reservations.check(&caller(terminal), "dev", Instant::now())? {
        Response::Error { message, .. } => Some(message),
        other => panic!("expected a refusal, got {other:?}"),
    }
}

#[test]
fn a_chat_and_an_outside_agent_cannot_both_hold_a_machine() {
    let dir = tempfile::tempdir().unwrap();
    let broker = broker(dir.path());
    let mut reservations = Reservations::default();
    assert!(reserve(&mut reservations, &broker.socket).is_none());
    let driver = broker.driver().unwrap();
    assert_eq!(driver.display_name(), "Claude (forecast / week-view)");

    let outside = Owner::new("cursor", "Cursor", OwnerKind::Agent).unwrap();
    let Claimed::Refused(message) = claim_at(&broker.socket, "dev", &outside) else {
        panic!("the outside agent must be refused");
    };
    assert!(
        message.contains("Claude (forecast / week-view)"),
        "{message}"
    );

    // Released here, it is free there, and then the chat is the one refused.
    reservations.change(&caller("t1"), "dev", true, Instant::now(), Ok(()));
    keep(&mut reservations, &broker.socket);
    assert!(matches!(
        claim_at(&broker.socket, "dev", &outside),
        Claimed::Held(_)
    ));
    let refusal = reserve(&mut reservations, &broker.socket);
    assert!(
        matches!(&refusal, Some(Response::Error { code: ErrorCode::Busy, message })
            if message.contains("Cursor")),
        "{refusal:?}"
    );
    assert!(reservations.0.is_empty());
}

/// A chat may ask twice at once. The second waits for the first one's answer
/// and shares it, so no refusal undoes what the first had won.
#[test]
fn two_claims_from_one_pane_share_one_answer() {
    let dir = tempfile::tempdir().unwrap();
    let broker = broker(dir.path());
    let mut reservations = Reservations::default();
    let ask = |reservations: &mut Reservations| {
        reservations.change(&caller("t1"), "dev", false, Instant::now(), Ok(()));
        reservations.begin_claim(&caller("t1"), "dev")
    };
    assert!(matches!(ask(&mut reservations), Next::Ask(_)));
    assert!(matches!(ask(&mut reservations), Next::Wait));
    // Nor does keeping up ask meanwhile.
    assert!(reservations.errands(Instant::now()).is_empty());

    let won = claim_at(&broker.socket, "dev", &chat());
    assert_eq!(
        reservations.claimed(&caller("t1"), "dev", chat(), won),
        None
    );
    assert!(matches!(ask(&mut reservations), Next::Done(None)));
    keep(&mut reservations, &broker.socket);
    assert_eq!(broker.driver().unwrap().label, "Claude");

    // Refused, both are told so.
    reservations.change(&caller("t1"), "dev", true, Instant::now(), Ok(()));
    assert!(matches!(ask(&mut reservations), Next::Ask(ended) if ended.len() == 1));
    let lost = Claimed::Refused("dev is held by Cursor".into());
    assert!(
        reservations
            .claimed(&caller("t1"), "dev", chat(), lost)
            .is_some()
    );
    assert!(matches!(
        reservations.begin_claim(&caller("t1"), "dev"),
        Next::Done(Some(_))
    ));
}

/// The broker is asked again for a chat that then lets the machine go. Whoever
/// reserves it next must not end up with the lease in the first one's name.
#[test]
fn a_late_answer_never_goes_to_the_next_owner() {
    let dir = tempfile::tempdir().unwrap();
    let mut reservations = Reservations::default();
    let socket = dir.path().join("broker.sock");
    assert!(reserve(&mut reservations, &socket).is_none());
    let broker = broker(dir.path());
    let errands = reservations.errands(Instant::now());
    let late = run(&socket, errands);
    assert_eq!(broker.driver().unwrap().label, "Claude");

    let now = Instant::now();
    reservations.change(&caller("t1"), "dev", true, now, Ok(()));
    reservations.change(&caller("t2"), "dev", false, now, Ok(()));
    assert!(matches!(
        reservations.begin_claim(&caller("t2"), "dev"),
        Next::Wait
    ));
    for news in late {
        reservations.settle(news);
    }
    // The first one's lease is given back, and the second asks for its own.
    let Next::Ask(ended) = reservations.begin_claim(&caller("t2"), "dev") else {
        panic!("the next owner must ask the broker itself");
    };
    assert_eq!(ended.len(), 1);
    run(&socket, ended.into_iter().map(Errand::Release).collect());
    let codex = Owner::new("sheprd:core:t2", "Codex", OwnerKind::Agent).unwrap();
    let claimed = claim_at(&socket, "dev", &codex);
    assert!(matches!(claimed, Claimed::Held(_)));
    assert_eq!(
        reservations.claimed(&caller("t2"), "dev", codex, claimed),
        None
    );
    keep(&mut reservations, &socket);
    assert_eq!(broker.driver().unwrap().label, "Codex");
}

#[test]
fn a_person_in_the_vm_app_pauses_the_chat_and_hands_back() {
    let dir = tempfile::tempdir().unwrap();
    let broker = broker(dir.path());
    let mut reservations = Reservations::default();
    reserve(&mut reservations, &broker.socket);
    let person = broker.take_over(true);
    keep(&mut reservations, &broker.socket);
    let message = check(&mut reservations, "t1").unwrap();
    assert!(message.contains("Sheprd VM is using dev"), "{message}");
    // `claim --wait` retries on busy, so it waits for the hand back.
    let again = reservations.change(&caller("t1"), "dev", false, Instant::now(), Ok(()));
    assert!(matches!(
        again,
        Response::Error {
            code: ErrorCode::Busy,
            ..
        }
    ));

    broker.call(Request::HandBack { lease_id: person });
    keep(&mut reservations, &broker.socket);
    assert_eq!(check(&mut reservations, "t1"), None);

    // Taken for good, the chat hears so until it claims again; others are free
    // to ask at once.
    let person = broker.take_over(false);
    keep(&mut reservations, &broker.socket);
    assert!(
        check(&mut reservations, "t1")
            .unwrap()
            .contains("no longer yours")
    );
    broker.call(Request::Release { lease_id: person });
    assert!(reserve(&mut reservations, &broker.socket).is_none());
    assert_eq!(check(&mut reservations, "t1"), None);
}

#[test]
fn a_broker_may_stop_and_start_during_a_claim() {
    let dir = tempfile::tempdir().unwrap();
    let mut reservations = Reservations::default();
    let socket = dir.path().join("broker.sock");
    // None runs yet: the reservation works alone.
    assert!(reserve(&mut reservations, &socket).is_none());
    keep(&mut reservations, &socket);
    assert_eq!(check(&mut reservations, "t1"), None);
    assert!(check(&mut reservations, "t2").is_some());

    for _ in 0..2 {
        let broker = broker(dir.path());
        keep(&mut reservations, &socket);
        assert_eq!(broker.driver().unwrap().label, "Claude");
        broker.take_over(true);
        keep(&mut reservations, &socket);
        assert!(check(&mut reservations, "t1").is_some());
        // The person's hold goes with the broker that kept it.
        broker.server.shutdown();
        keep(&mut reservations, &socket);
        assert_eq!(check(&mut reservations, "t1"), None);
    }
}

/// A broker that answers but does not grant the machine may know of someone who
/// has it, so its error never counts as there being no broker.
#[test]
fn a_broker_that_fails_does_not_let_the_agent_drive() {
    let dir = tempfile::tempdir().unwrap();
    let mut reservations = Reservations::default();
    let socket = dir.path().join("broker.sock");
    // Reserved while none runs, and then one that does not know the machine.
    reservations.change(&caller("t1"), "gone", false, Instant::now(), Ok(()));
    let alone = claim_at(&socket, "gone", &chat());
    assert_eq!(alone, Claimed::NoBroker);
    assert_eq!(
        reservations.claimed(&caller("t1"), "gone", chat(), alone),
        None
    );
    let _broker = broker(dir.path());
    keep(&mut reservations, &socket);
    let held_up = reservations.check(&caller("t1"), "gone", Instant::now());
    assert!(
        matches!(&held_up, Some(Response::Error { code: ErrorCode::Busy, message })
            if message.contains("did not grant it")),
        "{held_up:?}"
    );

    // Claimed anew, it is refused and nothing stays reserved.
    reservations.change(&caller("t1"), "gone", true, Instant::now(), Ok(()));
    reservations.change(&caller("t1"), "gone", false, Instant::now(), Ok(()));
    let failed = claim_at(&socket, "gone", &chat());
    assert!(matches!(failed, Claimed::Failed(_)), "{failed:?}");
    assert!(matches!(
        reservations.claimed(&caller("t1"), "gone", chat(), failed),
        Some(Response::Error {
            code: ErrorCode::Failed,
            ..
        })
    ));
    assert!(reservations.0.is_empty());
}

#[test]
fn an_idle_reservation_frees_the_broker_too() {
    let dir = tempfile::tempdir().unwrap();
    let broker = broker(dir.path());
    let mut reservations = Reservations::default();
    reserve(&mut reservations, &broker.socket);
    let errands = reservations.errands(Instant::now() + IDLE);
    assert!(matches!(errands.as_slice(), [Errand::Release(_)]));
    run(&broker.socket, errands);
    assert_eq!(broker.driver(), None);
}

#[test]
fn the_person_at_sheprd_lets_their_own_agent_in() {
    let dir = tempfile::tempdir().unwrap();
    let broker = broker(dir.path());
    let person = crate::machine::broker::sheprd_human_owner();
    let touch = || Request::TakeOver {
        machine: "dev".into(),
        owner: person.clone(),
        ttl_seconds: None,
        keep_machine: true,
        keep_driver: true,
    };
    broker.call(touch());
    assert!(matches!(
        claim_at(&broker.socket, "dev", &chat()),
        Claimed::Held(_)
    ));
    assert_eq!(broker.driver().unwrap().label, "Claude");

    // Not when that would lose an outside agent its place.
    broker.call(touch());
    let other = Owner::new("sheprd:core:t9", "Codex", OwnerKind::Agent).unwrap();
    assert!(matches!(
        claim_at(&broker.socket, "dev", &other),
        Claimed::Refused(_)
    ));
}

#[test]
fn owners_fit_the_broker_whatever_the_names() {
    let long = "é".repeat(200);
    for text in ["", " \n", "tab\tbed", &long] {
        assert!(Owner::new(bounded(text), bounded(text), OwnerKind::Agent).is_ok());
    }
}
