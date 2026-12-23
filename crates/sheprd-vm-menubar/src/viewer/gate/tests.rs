#![allow(clippy::unwrap_used)]

use super::*;

fn lease(id: &str) -> Option<LeaseId> {
    Some(LeaseId::new(id))
}

fn holds() -> Answer {
    Answer::Holds { at: Instant::now() }
}

#[test]
fn input_waits_for_the_broker_and_keeps_its_order() {
    let mut gate = Gate::default();
    assert_eq!(gate.push(None, "up"), Some("up"));
    assert_eq!(gate.push(lease("a"), "a down"), None);
    assert_eq!(gate.ask(), lease("a"));
    assert_eq!(gate.push(None, "a up"), None);
    assert_eq!(gate.push(lease("a"), "b down"), None);
    assert_eq!(gate.ask(), None, "one question at a time");
    assert_eq!(gate.answer(&holds()), ["a down", "a up", "b down"]);
    assert_eq!(gate.ask(), None);
}

#[test]
fn once_the_lease_is_lost_only_letting_go_passes() {
    for answer in [Answer::Lost, Answer::Unknown] {
        let mut gate = Gate::default();
        gate.push(lease("a"), "down");
        gate.ask();
        gate.push(None, "up");
        // Taken over again meanwhile: that lease has a question of its own.
        gate.push(lease("b"), "again");
        assert_eq!(gate.answer(&answer), ["up"]);
        assert_eq!(gate.ask(), lease("b"));
        assert_eq!(gate.answer(&holds()), ["again"]);
    }
}

#[test]
fn an_answer_that_came_late_is_asked_for_again() {
    let mut gate = Gate::default();
    gate.push(lease("a"), "down");
    gate.ask();
    let late = Answer::Holds {
        at: Instant::now().checked_sub(FRESH * 2).unwrap(),
    };
    assert!(gate.answer(&late).is_empty());
    assert_eq!(gate.ask(), lease("a"));
    assert_eq!(gate.answer(&holds()), ["down"]);
}

#[test]
fn without_a_broker_no_input_passes() {
    let dir = tempfile::tempdir().unwrap();
    let mut broker = Broker::new(dir.path().join("broker.sock"));
    assert_eq!(broker.check("dev", &LeaseId::new("a")), Answer::Unknown);
}

#[test]
fn a_silent_broker_holds_back_only_so_much() {
    let mut gate = Gate::default();
    for _ in 0..2 * MOST_WAITING {
        gate.push(lease("a"), "down");
    }
    gate.push(None, "up");
    assert_eq!(gate.waiting.len(), MOST_WAITING + 1);
    assert_eq!(gate.close(), ["up"]);
}
