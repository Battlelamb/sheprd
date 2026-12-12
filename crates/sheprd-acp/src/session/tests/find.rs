use super::*;
use crate::session::temporary::IDLE;
use sheprd_chat_protocol::find::Find;
use std::time::{Duration, Instant};

const LATER: Duration = Duration::from_secs(60);

#[test]
fn a_finder_sends_the_search_as_the_persons_words_with_what_it_knew() {
    let mut harness = ready();
    harness.session.find(Find {
        prompt: "Find “analyrics”".to_owned(),
        places: "- Analytics · sheprd://workspace/w1?on=local\n".to_owned(),
        ask: false,
    });
    let sent = harness.last_request("session/prompt").to_string();
    assert!(sent.contains("sheprd://workspace/w1?on=local"), "{sent}");
    let EntryKind::User { text, .. } = &harness.transcript().entries[0].kind else {
        panic!("no prompt");
    };
    assert_eq!(text, "Find “analyrics”");
    assert!(harness.transcript().briefs.is_empty(), "not a brief");
}

#[test]
fn a_finder_ends_itself_once_idle_and_other_chats_never_do() {
    let mut harness = ready();
    assert_eq!(
        harness.session.take_expiry(Instant::now() + IDLE * 100),
        None
    );

    harness.session.find(Find::default());
    let id = prompt(&mut harness, 1, "Find “2206”");
    // At work, it gets more time.
    let mut now = Instant::now() + IDLE + LATER;
    assert_eq!(harness.session.take_expiry(now), None);
    harness.respond(id, json!({"stopReason": "end_turn"}));

    let view = harness.subscribe(9, false, None);
    drain(&view);
    assert_eq!(harness.session.take_expiry(now), None, "just used");
    now += IDLE + LATER;
    assert!(harness.session.next_tick().is_some_and(|due| due <= now));
    assert_eq!(harness.session.take_expiry(now), Some(Flow::Exit));
    assert!(matches!(
        drain(&view).last(),
        Some(ServerMessage::Bye {
            reason: ByeReason::Exiting
        })
    ));
}

#[test]
fn a_finder_waits_for_an_answer_the_agent_asked_for() {
    let mut harness = ready();
    harness.session.find(Find::default());
    prompt(&mut harness, 1, "Find “2206”");
    ask_permission(&mut harness, 7);
    let now = Instant::now() + IDLE + LATER;
    assert_eq!(harness.session.take_expiry(now), None);
}
