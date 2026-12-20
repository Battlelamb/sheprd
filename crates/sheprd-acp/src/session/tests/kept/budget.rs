use super::*;
use sheprd_chat_protocol::{
    Cost, EndpointId, Usage,
    brief::{DelegatedTask, Delegation},
};

fn send(h: &mut Harness, text: &str) -> CommandId {
    h.command(
        1,
        Command::Prompt {
            text: text.into(),
            attachments: vec![],
            origin: None,
        },
    )
}

fn status(h: &mut Harness) -> String {
    send(h, "/budget");
    h.notices().pop().unwrap().1
}

fn result(tokens: u64) -> Value {
    json!({"stopReason":"end_turn","usage":{"inputTokens":2,"outputTokens":3,"cachedReadTokens":4,"thoughtTokens":1,"totalTokens":tokens}})
}

#[test]
fn budget_holds_fifo_until_extended_and_sent_and_survives_restart() {
    let dir = tempfile::tempdir().unwrap();
    let id = ThreadId::random();
    let mut h = kept(dir.path(), id, None);
    send(&mut h, "/budget set tokens=10 turns=4");
    assert!(h.prompts.borrow().is_empty());
    let first = prompt(&mut h, 1, "work");
    let queued = send(&mut h, "follow up");
    h.respond(first, result(10));
    assert!(h.transcript().queued[0].held);
    assert!(status(&mut h).contains("token limit"));
    h.command(1, Command::SendNow { id: queued });
    assert_eq!(*h.prompts.borrow(), ["work"]);
    send(&mut h, "/budget extend tokens=9");
    assert!(status(&mut h).contains("token limit"));
    send(&mut h, "/budget extend tokens=20");
    assert_eq!(*h.prompts.borrow(), ["work"]);
    h.command(1, Command::SendNow { id: queued });
    let second = h.last_request("session/prompt")["id"].as_i64().unwrap();
    assert_eq!(*h.prompts.borrow(), ["work", "follow up"]);
    h.respond(second, result(10));
    drop(h);
    let mut h = kept(dir.path(), id, Some("s1"));
    send(&mut h, "new");
    assert!(h.prompts.borrow().is_empty());
    assert!(status(&mut h).contains("20 reported"));
}

#[test]
fn missing_usage_pauses_only_the_cap_it_affects_and_manual_pause_is_independent() {
    let dir = tempfile::tempdir().unwrap();
    let mut h = kept(dir.path(), ThreadId::random(), None);
    send(&mut h, "/budget set tokens=50");
    let turn = prompt(&mut h, 1, "one");
    h.respond(turn, json!({"stopReason":"cancelled"}));
    assert!(status(&mut h).contains("token usage unknown"));
    send(&mut h, "/budget pause");
    send(&mut h, "/budget set turns=2");
    send(&mut h, "/budget set turns=0");
    send(&mut h, "/budget set turns=10 turns=30");
    send(&mut h, "blocked");
    assert!(status(&mut h).contains("manual pause"));
    send(&mut h, "/budget resume");
    let turn = prompt(&mut h, 1, "two");
    h.respond(turn, result(5));
    assert!(status(&mut h).contains("turn limit"));
    assert_eq!(*h.prompts.borrow(), ["one", "two"]);
}

#[test]
fn context_occupancy_is_never_charged_and_fallbacks_are_estimates() {
    let dir = tempfile::tempdir().unwrap();
    let mut h = kept(dir.path(), ThreadId::random(), None);
    send(&mut h, "/budget set tokens=9");
    let usage = |micros| Usage {
        cost: Some(Cost {
            currency: "USD".into(),
            micros,
        }),
        used: 75000,
        size: 100000,
    };
    h.session.transcript.usage = Some(usage(30));
    let turn = prompt(&mut h, 1, "task");
    h.session.transcript.usage = Some(usage(80));
    h.respond(turn, result(0));
    let report = status(&mut h);
    assert!(report.contains("0 reported + 9 estimated"));
    assert!(report.contains("50 estimated micro-USD"));
    assert!(report.contains("token limit"));
}

#[test]
fn active_parent_and_local_descendants_share_the_last_slot() {
    let dir = tempfile::tempdir().unwrap();
    let endpoint = EndpointId::random();
    let mut parent = kept(dir.path(), ThreadId::random(), None);
    parent.session.pod_chat = Some(endpoint.clone());
    send(&mut parent, "/budget set turns=2");
    let turn = prompt(&mut parent, 1, "delegate");
    let started_ms = parent.transcript().turn.unwrap().started_ms;
    let child = |started_ms| {
        let mut h = kept(dir.path(), ThreadId::random(), None);
        let link = Delegation {
            endpoint: endpoint.clone(),
            started_ms,
        };
        h.session.transcript.delegation = Some(DelegatedTask::new(link, "brief"));
        h.session.brief(crate::briefs::Brief {
            from: Some(Agent::Claude),
            text: "brief".into(),
        });
        h
    };
    let mut a = child(started_ms);
    let mut b = child(started_ms);
    assert_eq!(*a.prompts.borrow(), ["brief"]);
    assert!(b.prompts.borrow().is_empty());
    send(&mut b, "/budget off");
    assert!(b.notices().last().unwrap().1.contains("root thread"));
    let request = a.last_request("session/prompt")["id"].as_i64().unwrap();
    a.respond(request, result(10));
    parent.respond(turn, result(20));
    let report = status(&mut parent);
    assert!(report.contains("1 delegated"));
    assert!(report.contains("30 reported"));
    assert_eq!(*child(started_ms - 1).prompts.borrow(), ["brief"]);
}

#[test]
fn interrupted_reservations_and_corrupt_records_never_give_free_dispatch() {
    let dir = tempfile::tempdir().unwrap();
    let id = ThreadId::random();
    let mut h = kept(dir.path(), id, None);
    send(&mut h, "/budget set tokens=30");
    prompt(&mut h, 1, "one");
    drop(h);
    let mut h = kept(dir.path(), id, Some("s1"));
    send(&mut h, "two");
    assert!(h.prompts.borrow().is_empty());
    assert!(status(&mut h).contains("1 interrupted"));
    std::fs::write(
        dir.path().join("budgets-v1").join(format!("{id}.json")),
        b"{",
    )
    .unwrap();
    send(&mut h, "three");
    assert!(h.prompts.borrow().is_empty());
    assert!(h.notices().last().unwrap().1.contains("invalid budget"));
}

#[test]
fn budget_cli_accepts_only_a_thread_and_optional_json() {
    use crate::cli::{Parsed, parse};
    let thread = ThreadId::random();
    let id = thread.to_string();
    let args = |list: &[&str]| {
        list.iter()
            .map(std::ffi::OsString::from)
            .collect::<Vec<_>>()
    };
    assert_eq!(
        parse(args(&["budget", &id, "--json"])),
        Ok(Parsed::Budget { thread, json: true })
    );
    assert!(parse(args(&["budget", "../secret"])).is_err());
    assert!(parse(args(&["budget", &id, "off"])).is_err());
    assert_eq!(parse(args(&["budget", "--help"])), Ok(Parsed::Help));
}

#[test]
fn elapsed_time_blocks_future_work_without_interrupting_the_turn() {
    let dir = tempfile::tempdir().unwrap();
    let mut h = kept(dir.path(), ThreadId::random(), None);
    send(&mut h, "/budget set seconds=10");
    let turn = prompt(&mut h, 1, "active");
    h.session.transcript.turn.as_mut().unwrap().started_ms = now_ms() - 11_000;
    send(&mut h, "waiting");
    assert_eq!(h.transcript().status, Status::Working);
    h.respond(turn, result(30));
    assert!(status(&mut h).contains("time limit"));
    assert!(h.transcript().queued[0].held);
    send(&mut h, "/budget off");
    assert_eq!(*h.prompts.borrow(), ["active"]);
}

#[test]
fn two_simultaneous_delegations_cannot_both_take_one_slot() {
    let dir = tempfile::tempdir().unwrap();
    let endpoint = EndpointId::random();
    let mut root = kept(dir.path(), ThreadId::random(), None);
    root.session.pod_chat = Some(endpoint.clone());
    send(&mut root, "/budget set turns=2");
    prompt(&mut root, 1, "delegate");
    let parent = Delegation {
        endpoint,
        started_ms: root.transcript().turn.unwrap().started_ms,
    };
    let barrier = std::sync::Barrier::new(2);
    let dispatch = || {
        let mut child = kept(dir.path(), ThreadId::random(), None);
        child.session.transcript.delegation = Some(DelegatedTask::new(parent.clone(), "brief"));
        barrier.wait();
        child.session.brief(crate::briefs::Brief {
            from: Some(Agent::Claude),
            text: "brief".into(),
        });
        child.prompts.borrow().len()
    };
    std::thread::scope(|scope| {
        let left = scope.spawn(dispatch);
        let right = scope.spawn(dispatch);
        assert_eq!(left.join().unwrap() + right.join().unwrap(), 1);
    });
    assert!(status(&mut root).contains("2 turns / 2"));
}

#[test]
fn rejected_dispatch_returns_the_slot_without_fabricating_usage() {
    let dir = tempfile::tempdir().unwrap();
    let id = ThreadId::random();
    let mut h = kept(dir.path(), id, None);
    send(&mut h, "/budget set turns=1 tokens=20");
    std::fs::create_dir(dir.path().join(format!("{id}.turns"))).unwrap();
    send(&mut h, "rejected");
    assert!(h.prompts.borrow().is_empty());
    let report = status(&mut h);
    assert!(report.contains("0 turns / 1"));
    assert!(report.contains("0 interrupted"));
    assert!(report.contains("Task budget active"));
}
