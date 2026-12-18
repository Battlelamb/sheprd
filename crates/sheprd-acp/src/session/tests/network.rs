use super::*;
use std::time::Duration;

fn dns() -> wire::Error {
    crate::harness::out::failure(
        "dns error: failed to lookup address information: Temporary failure in name resolution",
    )
}

fn queue(h: &mut Harness) {
    h.command(
        0,
        Command::Prompt {
            origin: None,
            text: "next".into(),
            attachments: vec![],
        },
    );
}

#[test]
fn network_recovery_preserves_turn_and_queue() {
    let mut h = ready();
    let first = prompt(&mut h, 0, "one");
    let started = h.transcript().turn;
    queue(&mut h);
    h.fail(first, dns());
    assert_eq!(h.transcript().turn, started);
    assert_eq!(h.transcript().status, Status::Working);
    let at = h.session.next_tick().unwrap();
    h.session.tick(at - Duration::from_millis(1));
    assert!(h.sent().is_empty());
    h.session.tick(at);
    let retry = h.last_request("session/prompt");
    assert_eq!(retry["params"]["sessionId"], "s1");
    assert_eq!(retry["params"]["prompt"][1]["text"], "one");
    let second = retry["id"].as_i64().unwrap();
    assert_ne!(first, second);
    h.respond(first, json!({"stopReason":"end_turn"}));
    h.session.tick(at + Duration::from_secs(60));
    assert!(h.sent().is_empty());
    assert_eq!(*h.prompts.borrow(), ["one"]);
    h.respond(second, json!({"stopReason":"end_turn"}));
    assert_eq!(
        h.last_request("session/prompt")["params"]["prompt"][0]["text"],
        "next"
    );
    assert_eq!(*h.prompts.borrow(), ["one", "next"]);
}

#[test]
fn network_disconnect_before_any_update_guards_each_retry_once() {
    let mut h = ready();
    let original = "tag v2 and push";
    let mut id = prompt(&mut h, 0, original);
    for error in [
        crate::harness::out::failure(
            "stream disconnected before completion: error sending request",
        ),
        dns(),
    ] {
        h.fail(id, error);
        h.session.tick(h.session.next_tick().unwrap());
        let retry = h.last_request("session/prompt");
        let blocks = retry["params"]["prompt"].as_array().unwrap();
        assert_eq!(blocks.len(), 2);
        let guard = blocks[0]["text"].as_str().unwrap();
        assert!(guard.contains("Check what already completed"));
        assert!(guard.contains("Do not repeat completed actions"));
        assert_eq!(blocks[1]["text"], original);
        id = retry["id"].as_i64().unwrap();
    }
    assert_eq!(*h.prompts.borrow(), [original]);
}

#[test]
fn network_after_progress_continues_without_replaying_input() {
    let mut h = ready();
    let first = prompt(&mut h, 0, "deploy once");
    h.agent_says("Deployed.");
    h.fail(
        first,
        crate::harness::out::failure("getaddrinfo EAI_AGAIN api.example"),
    );
    h.session.tick(h.session.next_tick().unwrap());
    let retry = h.last_request("session/prompt");
    let blocks = &retry["params"]["prompt"];
    assert_eq!(blocks.as_array().unwrap().len(), 1);
    assert!(
        blocks[0]["text"]
            .as_str()
            .unwrap()
            .contains("Continue the previous request")
    );
    assert!(!blocks.to_string().contains("deploy once"));
    h.respond(
        retry["id"].as_i64().unwrap(),
        json!({"stopReason":"end_turn"}),
    );
    assert_eq!(h.transcript().status, Status::Idle);
    assert_eq!(
        h.transcript()
            .entries
            .iter()
            .filter(|e| matches!(e.kind, EntryKind::Turn(_)))
            .count(),
        1
    );
}

#[test]
fn network_stop_during_backoff_or_racing_a_failure_never_restarts() {
    for waiting in [true, false] {
        let mut h = ready();
        let first = prompt(&mut h, 0, "one");
        queue(&mut h);
        if waiting {
            h.fail(first, dns());
        }
        h.command(0, Command::Cancel);
        if !waiting {
            h.last_request("session/cancel");
            h.fail(first, dns());
        }
        assert_eq!(h.transcript().status, Status::Idle);
        assert!(h.transcript().queued[0].held);
        h.session
            .tick(std::time::Instant::now() + Duration::from_secs(120));
        assert!(h.sent().is_empty());
    }
}

#[test]
fn network_retry_is_bounded_and_excludes_other_errors() {
    let mut h = ready();
    let mut id = prompt(&mut h, 0, "one");
    for _ in 0..12 {
        h.fail(id, dns());
        h.session.tick(h.session.next_tick().unwrap());
        id = h.last_request("session/prompt")["id"].as_i64().unwrap();
    }
    h.fail(id, dns());
    assert_eq!(h.transcript().status, Status::Idle);
    for error in [
        crate::harness::out::sign_in("dns error"),
        crate::harness::out::failure("quota exceeded"),
        wire::Error::invalid_params(),
    ] {
        let id = prompt(&mut h, 0, "two");
        h.fail(id, error);
        assert!(h.session.recovery.deadline().is_none());
    }
}

#[test]
fn network_wait_ends_on_exit_or_context_reset() {
    for exit in [false, true] {
        let mut h = ready();
        let id = prompt(&mut h, 0, "one");
        h.fail(id, dns());
        let deadline = h.session.recovery.deadline().unwrap();
        if exit {
            h.session.exited(Some(1), &[]);
        } else {
            let crate::harness::Out::Session(reset) =
                crate::harness::reset::reset("s1", Some("s2"))
            else {
                panic!()
            };
            h.input(Input::Agent(HarnessId::default(), reset));
        }
        h.session.tick(deadline);
        assert!(h.session.turn.is_none());
        assert!(h.sent().is_empty());
    }
}
