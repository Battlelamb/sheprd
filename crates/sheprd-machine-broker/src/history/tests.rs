#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use super::{store::Store, *};
use crate::{BrokerEngine, engine::tests::FakeBackend};
use sheprd_machine_broker_client::protocol::{
    ClaimTarget, LeaseId, LeasePolicy, MachineState, Owner, OwnerContext, OwnerKind, Reply,
    Request, TurnEnd,
};
use sheprd_machine_protocol::Request as AgentRequest;

type Engine = BrokerEngine<FakeBackend>;

fn engine(path: &Path) -> Engine {
    let engine =
        BrokerEngine::new(FakeBackend::default().with_machine("dev", MachineState::Running));
    engine.keep_history(path.to_owned()).unwrap();
    engine
}

fn lease(reply: Reply) -> LeaseId {
    match reply {
        Reply::Claimed { lease } => lease.lease_id,
        other => panic!("expected claimed, got {other:?}"),
    }
}

fn claim(engine: &Engine) -> LeaseId {
    let context = OwnerContext::new("forecast", Some("week-view".into())).unwrap();
    let request = Request::Claim {
        target: ClaimTarget::Machine { name: "dev".into() },
        owner: Owner::new("claude", "Claude Code", OwnerKind::Agent)
            .unwrap()
            .with_context(Some(context)),
        policy: LeasePolicy::default(),
    };
    lease(engine.handle(request).unwrap())
}

fn take_over(engine: &Engine) -> LeaseId {
    let request = Request::TakeOver {
        machine: "dev".into(),
        owner: Owner::new("person", "Fabien", OwnerKind::Human).unwrap(),
        ttl_seconds: None,
        keep_machine: false,
        keep_driver: true,
    };
    lease(engine.handle(request).unwrap())
}

fn guest(engine: &Engine, lease_id: &LeaseId, request: AgentRequest) {
    engine
        .handle(Request::Agent {
            lease_id: lease_id.clone(),
            request,
        })
        .unwrap();
}

fn history(engine: &Engine) -> History {
    match engine.handle(Request::History {
        since_ms: None,
        until_ms: None,
        limit: None,
    }) {
        Ok(Reply::History { history }) => history,
        other => panic!("expected history, got {other:?}"),
    }
}

/// Each turn as `who: how it ended`, oldest first.
fn turns(history: &History) -> Vec<(String, Option<TurnEnd>)> {
    let turns = history.turns.iter().rev();
    turns
        .map(|turn| (turn.owner.display_name(), turn.end))
        .collect()
}

const CLAUDE: &str = "Claude Code (forecast / week-view)";

#[test]
fn a_hand_back_makes_three_turns_that_survive_a_restart() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("history.sqlite3");
    let first = engine(&path);
    let agent = claim(&first);
    guest(
        &first,
        &agent,
        AgentRequest::Exec {
            argv: vec!["ls".into()],
            cwd: None,
            timeout_ms: 1000,
        },
    );
    guest(&first, &agent, AgentRequest::Screenshot);
    let person = take_over(&first);
    // The waiting agent's sign of life must not touch the person's turn.
    first
        .handle(Request::Renew {
            lease_id: agent.clone(),
            ttl_seconds: None,
        })
        .unwrap();
    guest(&first, &person, AgentRequest::Type { text: "hi".into() });
    first
        .handle(Request::HandBack { lease_id: person })
        .unwrap();

    let live = history(&first);
    let expected = |last| {
        vec![
            (CLAUDE.to_owned(), Some(TurnEnd::Parked)),
            ("Fabien".to_owned(), Some(TurnEnd::HandedBack)),
            (CLAUDE.to_owned(), last),
        ]
    };
    assert_eq!(turns(&live), expected(None));
    let counts: Vec<_> = live
        .turns
        .iter()
        .rev()
        .map(|turn| (turn.commands, turn.screenshots, turn.inputs))
        .collect();
    assert_eq!(counts, [(1, 1, 0), (0, 0, 1), (0, 0, 0)]);
    let actions: Vec<_> = live
        .events
        .iter()
        .rev()
        .map(|event| event.action.as_str())
        .collect();
    assert_eq!(
        actions,
        ["claim", "parked", "take_over", "hand_back", "resumed"]
    );

    drop(first);
    let restarted = history(&engine(&path));
    assert_eq!(turns(&restarted), expected(Some(TurnEnd::Interrupted)));
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        let mode = std::fs::metadata(&path).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
    }
}

#[test]
fn a_crash_ends_open_turns_when_they_were_last_seen() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("history.sqlite3");
    let owner = Owner::new("claude", "Claude", OwnerKind::Agent).unwrap();
    let store = Store::open(&path, 0).unwrap();
    let row = store.start_turn("dev", &owner, 1_000).unwrap();
    store
        .update_turn(row, &store::Counts::default(), 5_000)
        .unwrap();
    drop(store);

    let turn = Store::open(&path, 90_000)
        .unwrap()
        .query(None, None, 10)
        .unwrap()
        .turns
        .remove(0);
    assert_eq!(turn.ended_ms, Some(5_000));
    assert_eq!(turn.end, Some(TurnEnd::Interrupted));
}

#[test]
fn queries_take_turns_overlapping_the_range_and_say_when_some_are_left_out() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(&dir.path().join("h.sqlite3"), 0).unwrap();
    let owner = Owner::new("claude", "Claude", OwnerKind::Agent).unwrap();
    for start in [100, 200, 300] {
        let row = store.start_turn("dev", &owner, start).unwrap();
        store.end_turn(row, start + 50, TurnEnd::Released).unwrap();
    }
    let starts = |since, until, limit| {
        let history = store.query(since, until, limit).unwrap();
        let starts: Vec<u64> = history.turns.iter().map(|turn| turn.started_ms).collect();
        (starts, history.truncated)
    };
    assert_eq!(starts(Some(220), None, 10), (vec![300, 200], false));
    assert_eq!(starts(None, Some(200), 10), (vec![100], false));
    assert_eq!(starts(None, None, 2), (vec![300, 200], true));

    // Thirty days on, they are gone.
    store.prune(31 * 24 * 60 * 60 * 1000).unwrap();
    assert_eq!(starts(None, None, 10), (vec![], false));
}

#[test]
fn leases_work_without_a_usable_file_and_history_says_why() {
    let dir = tempfile::tempdir().unwrap();
    // A file where the folder should be.
    std::fs::write(dir.path().join("taken"), b"").unwrap();
    let engine = engine(&dir.path().join("taken").join("history.sqlite3"));
    let agent = claim(&engine);
    guest(&engine, &agent, AgentRequest::Screenshot);
    let history = history(&engine);
    assert!(history.turns.is_empty());
    assert!(history.problem.is_some());
}

#[test]
fn a_damaged_file_is_set_aside() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("history.sqlite3");
    let damaged = b"this is not a database, whatever its name says".repeat(100);
    std::fs::write(&path, &damaged).unwrap();
    let engine = engine(&path);
    claim(&engine);
    let history = history(&engine);
    assert_eq!((history.turns.len(), history.problem), (1, None));
    assert_eq!(
        std::fs::read(dir.path().join("history.damaged")).unwrap(),
        damaged
    );
}

#[test]
fn an_engine_that_keeps_none_says_so() {
    let engine = BrokerEngine::new(FakeBackend::default());
    assert!(history(&engine).problem.is_some());
}

/// The audit log's promise, held to the bytes on disk.
#[test]
fn nothing_typed_run_or_explained_reaches_the_file() {
    let dir = tempfile::tempdir().unwrap();
    let engine = engine(&dir.path().join("history.sqlite3"));
    let agent = claim(&engine);
    guest(
        &engine,
        &agent,
        AgentRequest::Type {
            text: "hunter2-typed".into(),
        },
    );
    guest(
        &engine,
        &agent,
        AgentRequest::Exec {
            argv: vec!["echo".into(), "hunter2-argv".into()],
            cwd: Some("/hunter2-cwd".into()),
            timeout_ms: 1000,
        },
    );
    engine
        .handle(Request::PauseForHuman {
            lease_id: agent,
            reason: "hunter2-reason".into(),
        })
        .unwrap();
    assert_eq!(history(&engine).turns.len(), 1);
    drop(engine);
    let mut kept = Vec::new();
    for file in std::fs::read_dir(dir.path()).unwrap() {
        kept.extend(std::fs::read(file.unwrap().path()).unwrap());
    }
    let contains = |text: &str| kept.windows(text.len()).any(|part| part == text.as_bytes());
    assert!(contains("Claude Code") && contains("pause_for_human"));
    // The guest's own output, from the fake, is "Darwin".
    assert!(!contains("hunter2") && !contains("Darwin"));
}

#[test]
fn a_renamed_machine_keeps_its_past() {
    let dir = tempfile::tempdir().unwrap();
    let engine =
        BrokerEngine::new(FakeBackend::default().with_machine("dev", MachineState::Stopped));
    engine
        .keep_history(dir.path().join("history.sqlite3"))
        .unwrap();
    let lease_id = claim(&engine);
    engine.handle(Request::Release { lease_id }).unwrap();
    engine
        .handle(Request::RenameMachine {
            owner: Owner::new("person", "Fabien", OwnerKind::Human).unwrap(),
            machine: "dev".into(),
            name: "work".into(),
        })
        .unwrap();
    let kept = history(&engine);
    assert!(kept.turns.iter().all(|turn| turn.machine == "work"));
    assert_eq!(kept.turns.len(), 1);
    assert!(
        kept.events
            .iter()
            .all(|event| event.machine.as_deref() == Some("work"))
    );
}

#[test]
fn a_new_mac_has_no_state_folder_yet() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("sheprd/app/h.sqlite3");
    assert!(Store::open(&path, 0).is_ok());
}
