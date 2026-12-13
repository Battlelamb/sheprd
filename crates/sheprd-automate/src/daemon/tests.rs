use super::*;
use crate::testing::Fixture;
use std::time::Instant;

mod prs;
mod schedule;

/// Waits up to `limit` for `done`, polling.
fn wait_for(limit: Duration, mut done: impl FnMut() -> bool) -> bool {
    let deadline = Instant::now() + limit;
    while Instant::now() < deadline {
        if done() {
            return true;
        }
        thread::sleep(Duration::from_millis(100));
    }
    false
}

#[test]
fn the_daemon_runs_an_approved_script_on_request_and_shuts_down() {
    let fixture = Fixture::new();
    fixture.settings();
    let repo = fixture.repo();
    let script = fixture.script(
        &repo,
        "hello",
        "sheprd.manual({ name = \"greet\" }, function(fire) notify(\"hello on \" .. fire.date) end)\n",
    );
    let store = fixture.store();
    store.add_repo(&repo.to_string_lossy(), 1).unwrap();
    let source = Source::read(&script).unwrap();
    let path = script.to_string_lossy().into_owned();
    store.approve(&path, &source.hash, "test", 1).unwrap();

    let paths = fixture.paths.clone();
    let daemon = thread::spawn(move || serve(&paths));
    assert!(wait_for(Duration::from_secs(10), || Lock::held(
        &fixture.paths
    )));
    assert!(matches!(
        Lock::acquire(&fixture.paths),
        Err(Error::AlreadyRunning { .. })
    ));

    store
        .push_request(
            &RequestKind::RunNow {
                path: path.clone(),
                trigger: Some("greet".to_owned()),
                input: None,
            },
            runner::now(),
        )
        .unwrap();
    let finished = wait_for(Duration::from_secs(20), || {
        store
            .runs(Some(&path), 1)
            .unwrap()
            .first()
            .is_some_and(|run| run.state == RunState::Completed)
    });
    assert!(
        finished,
        "the run did not complete; calls: {}",
        fixture.calls()
    );
    assert!(
        fixture
            .calls()
            .contains("notification show hello --body hello on ")
    );

    store
        .push_request(&RequestKind::Shutdown, runner::now())
        .unwrap();
    daemon.join().unwrap().unwrap();
    // Released on return; a child another test starts at that moment can
    // hold a copy of the descriptor until it runs its program.
    assert!(wait_for(Duration::from_secs(5), || !Lock::held(
        &fixture.paths
    )));
    assert_eq!(store.daemon().unwrap().and_then(|beat| beat.pid), None);
}

#[test]
fn an_unapproved_script_never_runs() {
    let fixture = Fixture::new();
    fixture.settings();
    let repo = fixture.repo();
    let script = fixture.script(
        &repo,
        "sneaky",
        "sheprd.manual(function() notify(\"x\") end)\n",
    );
    let store = fixture.store();
    store.add_repo(&repo.to_string_lossy(), 1).unwrap();
    let path = script.to_string_lossy().into_owned();
    store.approve(&path, "not-its-hash", "test", 1).unwrap();
    let paths = fixture.paths.clone();
    let daemon = thread::spawn(move || serve(&paths));
    assert!(wait_for(Duration::from_secs(10), || store
        .script(&path)
        .unwrap()
        .is_some()));
    store
        .push_request(
            &RequestKind::RunNow {
                path: path.clone(),
                trigger: None,
                input: None,
            },
            runner::now(),
        )
        .unwrap();
    thread::sleep(Duration::from_secs(5));
    assert!(store.runs(Some(&path), 1).unwrap().is_empty());
    store
        .push_request(&RequestKind::Shutdown, runner::now())
        .unwrap();
    daemon.join().unwrap().unwrap();
    assert!(!fixture.calls().contains("notification"));
}

#[test]
fn manual_runs_pick_their_trigger() {
    let source = Source::new(
        "t",
        "sheprd.caps { agents_per_run = 0, tokens_per_day = 0, wall_time = \"1h\" }\n\
         sheprd.every(\"1h\", function() end)\n\
         sheprd.manual({ name = \"deploy\" }, function() end)\n\
         sheprd.manual(function() end)\n",
    );
    let plan = Plan::build(&source, sheprd_automation::Limits::default()).unwrap();
    assert_eq!(
        manual_trigger(&plan, None),
        Some(1),
        "the first manual trigger"
    );
    assert_eq!(manual_trigger(&plan, Some("deploy")), Some(1));
    assert_eq!(
        manual_trigger(&plan, Some("1")),
        Some(0),
        "by number from 1"
    );
    assert_eq!(manual_trigger(&plan, Some("9")), None);
    assert_eq!(manual_trigger(&plan, Some("nope")), None);
}

#[test]
fn runs_with_an_input_start_only_triggers_of_its_kind() {
    let source = Source::new(
        "t",
        "sheprd.caps { agents_per_run = 0, tokens_per_day = 0, wall_time = \"1h\" }\n\
         sheprd.manual({ name = \"deploy\" }, function() end)\n\
         sheprd.every(\"30m\", { name = \"gate\", for_each = \"pr\" }, function() end)\n\
         sheprd.manual({ name = \"review\", for_each = \"space\" }, function() end)\n",
    );
    let plan = Plan::build(&source, sheprd_automation::Limits::default()).unwrap();
    let pane = RunInput::pr_pane("w1-p3");
    let spaces = RunInput::spaces(["w4Y".to_owned()]);
    assert_eq!(
        input_trigger(&plan, None, &pane),
        Some(1),
        "the first pr one"
    );
    assert_eq!(input_trigger(&plan, Some("gate"), &pane), Some(1));
    assert_eq!(input_trigger(&plan, Some("2"), &pane), Some(1));
    assert_eq!(input_trigger(&plan, Some("deploy"), &pane), None);
    assert_eq!(input_trigger(&plan, Some("review"), &pane), None);
    assert_eq!(input_trigger(&plan, None, &spaces), Some(2));
    assert_eq!(input_trigger(&plan, Some("gate"), &spaces), None);
}

#[test]
fn inbox_one_shot_uses_the_normal_daemon_and_loses_authority_on_shutdown() {
    use sheprd_chat_protocol::inbox::Ticket;
    let fixture = Fixture::new();
    fixture.settings();
    let paths = fixture.paths.clone();
    let dir = paths
        .worktree_rail
        .as_ref()
        .unwrap()
        .with_file_name("chat-recovery");
    let store = fixture.store();
    let daemon = thread::spawn(move || serve(&paths));
    let ms = || u64::try_from(Timestamp::now().as_millisecond()).unwrap();
    let mut ticket = None;
    let active = wait_for(Duration::from_secs(8), || {
        let now = ms();
        ticket = Ticket::arm(&dir, now, now + 50).ok();
        ticket.is_some()
    });
    let released = active
        && wait_for(Duration::from_secs(8), || {
            ticket.as_ref().unwrap().released(ms())
        });
    store
        .push_request(&RequestKind::Shutdown, runner::now())
        .unwrap();
    daemon.join().unwrap().unwrap();
    assert!(released);
    assert!(!ticket.unwrap().released(ms()));
    assert!(Ticket::arm(&dir, ms(), ms() + 1000).is_err());
}
