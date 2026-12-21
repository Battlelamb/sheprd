//! `fleet status` says when this computer's log refuses changes for being
//! full, and stops saying so once the log is trimmed or takes a change.

use super::{checkpoint::fill_log_to, *};
use crate::control::fleet::{Body, HostKind, HostSeen, MAX_OPS};

/// A record change `node` signs on its own log as it stands, without the
/// checkpoint [`Fleet::sign`] would sign first.
fn record_change(node: &Node, now: u64) -> Op {
    let inner = node.fleet.inner();
    let log = inner.log.as_ref().unwrap();
    let host = log
        .state()
        .hosts
        .values()
        .find(|host| host.intro.kind == HostKind::Member)
        .unwrap();
    let mut record = host.record.clone();
    record.rev += 1;
    record.route = "route-full".into();
    let body = Body::HostSeen(HostSeen {
        record,
        signature: None,
    });
    log.draft(node.fleet.me(), now, body)
        .sign(node.fleet.key())
        .unwrap()
}

#[tokio::test(flavor = "multi_thread")]
async fn a_full_log_shows_in_status_until_it_is_trimmed() {
    let (http, _, _) = relay().await;
    let a = Node::new(http, 1).await;
    assert_eq!(a.ask(Ask::Found), Answer::Done);
    assert_eq!(a.view().full, None);

    let now = now_ms();
    fill_log_to(&a, MAX_OPS, now);
    let op = record_change(&a, now);
    a.fleet.receive(vec![op.clone()], now).unwrap();
    a.fleet.receive(vec![op], now + 1).unwrap();
    let full = a.view().full.expect("a full log shows in status");
    // Another fleet, as one founded after leaving this one, is not full.
    assert_eq!(a.fleet.full(FleetId([9; 32])), None);
    assert_eq!(full.since_ms, now);
    assert_eq!(full.last_ms, now + 1);
    assert_eq!(full.refusals, 2);

    // The next tick trims the log, and it is no longer full.
    a.fleet.tick(now + 2).unwrap();
    assert_eq!(a.view().full, None);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_change_the_log_takes_clears_full() {
    let (http, _, _) = relay().await;
    let a = Node::new(http, 1).await;
    assert_eq!(a.ask(Ask::Found), Answer::Done);
    let now = now_ms();
    fill_log_to(&a, MAX_OPS, now);
    a.fleet.receive(vec![record_change(&a, now)], now).unwrap();
    assert!(a.view().full.is_some());

    // Signing trims the log first, so the change lands.
    let op = record_change(&a, now);
    a.fleet.sign(op.body().clone(), now + 1).unwrap();
    assert_eq!(a.view().full, None);
}
