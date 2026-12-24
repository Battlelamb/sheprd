//! Members that checkpoint at about the same time: held back while their
//! logs differ, and shown and logged when a fleet split anyway.

use super::{
    checkpoint::{fill_log_to, plain_host},
    *,
};
use crate::{
    control::fleet::{
        CHECKPOINT_OPS_THRESHOLD, Log,
        exchange::digest,
        sync::{Applied, Apply},
    },
    fleet::split::SHOWN_AFTER_MS,
};

fn add_host(node: &Node, seed: u8) -> HostId {
    let host = plain_host(seed);
    node.ask(Ask::AddHost {
        intro: sync::text(&host.to_bytes().unwrap()),
        deny: Vec::new(),
    });
    host.id().unwrap()
}

fn log<T>(node: &Node, read: impl FnOnce(&Log) -> T) -> T {
    read(node.fleet.inner().log.as_ref().unwrap())
}

fn root(node: &Node) -> Option<OpId> {
    log(node, |log| log.root().map(Op::id))
}

/// Hands `to` what `from` holds that it lacks, as a sync does.
fn send(from: &Node, to: &Node, now: u64) -> Applied {
    let fleet = Some(from.view().fleet);
    let heads = log(to, |log| {
        log.sync_locators(sync::MAX_LOCATORS)
            .iter()
            .map(ToString::to_string)
            .collect()
    });
    let held = from
        .fleet
        .apply(
            &Apply {
                fleet: fleet.clone(),
                heads,
                ..Apply::default()
            },
            now,
        )
        .unwrap();
    to.fleet
        .apply(
            &Apply {
                fleet,
                heads: held.heads,
                ops: held.ops,
                checkpoint: held.checkpoint,
                ..Apply::default()
            },
            now,
        )
        .unwrap()
}

/// What the open session between `a` and `b` tells each of the other.
fn hello(a: &Node, b: &Node) {
    for (to, from) in [(a, b), (b, a)] {
        to.fleet
            .peers
            .said(from.fleet.me(), log(from, |log| digest(log.heads())));
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn connected_members_past_the_threshold_wait_for_each_other_and_converge() {
    let (a, b, _c) = idle().await;
    let now = now_ms();
    // Past every rank's threshold on both.
    fill_log_to(&a, CHECKPOINT_OPS_THRESHOLD + 3 * 64, now);
    b.fleet.receive(a.ops(), now).unwrap();
    // Each signs a change the other has not seen; neither write
    // checkpoints on its own.
    let (from_a, from_b) = (add_host(&a, 50), add_host(&b, 51));
    assert_eq!((root(&a), root(&b)), (None, None));

    // Checkpointing now would split them for good: both wait.
    hello(&a, &b);
    a.fleet.tick(now).unwrap();
    b.fleet.tick(now).unwrap();
    assert_eq!((root(&a), root(&b)), (None, None));

    // Level, they checkpoint at once, and end on one root.
    send(&a, &b, now);
    send(&b, &a, now);
    hello(&a, &b);
    a.fleet.tick(now).unwrap();
    b.fleet.tick(now).unwrap();
    assert!(root(&a).is_some() && root(&b).is_some());
    assert_eq!(send(&a, &b, now).refused, 0);
    assert_eq!(send(&b, &a, now).refused, 0);
    assert_eq!(root(&a), root(&b));
    for node in [&a, &b] {
        for host in [&from_a, &from_b] {
            assert!(log(node, |log| log.state().hosts.contains_key(host)));
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_nearly_full_log_checkpoints_though_a_peer_differs() {
    let (a, b, _c) = idle().await;
    let now = now_ms();
    fill_log_to(&a, crate::control::fleet::MAX_OPS - 64, now);
    hello(&a, &b);
    a.fleet.tick(now).unwrap();
    assert!(root(&a).is_some());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_split_that_lasts_shows_on_both_sides_until_the_log_moves_on() {
    let (a, b, _c) = idle().await;
    let now = now_ms();
    add_host(&a, 60);
    add_host(&b, 61);
    a.ask(Ask::Checkpoint);
    b.ask(Ask::Checkpoint);
    let roots = (root(&a).unwrap(), root(&b).unwrap());

    // Each lacks the other's change, so each refuses the other.
    assert!(send(&a, &b, now).refused > 0);
    assert!(send(&b, &a, now).refused > 0);
    let split = |node: &Node, at| log(node, |log| node.fleet.split(log, at).0);
    assert_eq!(split(&a, now), None, "one refusal is no split yet");

    let later = now + SHOWN_AFTER_MS;
    assert!(send(&a, &b, later).refused > 0);
    assert!(send(&b, &a, later).refused > 0);
    for (node, ours, theirs, behind) in [(&a, roots.0, roots.1, &a), (&b, roots.1, roots.0, &b)] {
        let split = split(node, later).expect("a lasting split shows");
        assert_eq!((split.since_ms, split.last_ms), (now, later));
        assert_eq!(split.root, Some(ours.to_string()));
        assert_eq!(split.others, vec![theirs.to_string()]);
        // It names the member whose change the other side lacks.
        let member = behind.fleet.me().short();
        assert!(split.reason.contains(&member), "{}", split.reason);
    }

    // Forgotten once peers stop sending it, and once this log moves on.
    assert_eq!(split(&a, later + SHOWN_AFTER_MS + 1), None);
    a.fleet.split.moved();
    assert_eq!(split(&a, later), None);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_split_into_more_sides_than_are_remembered_still_shows() {
    let (a, _b, _c) = idle().await;
    let checkpoints: Vec<Op> = (50..59)
        .map(|seed| {
            add_host(&a, seed);
            log(&a, |log| log.get(&log.heads()[0]).unwrap().clone())
        })
        .collect();
    // Nine sides, each heard from in turn every ten minutes.
    let now = now_ms();
    for round in 0..4 {
        for (side, checkpoint) in checkpoints.iter().enumerate() {
            let at = now + round * 10 * 60 * 1000 + side as u64;
            a.fleet.split.refused(checkpoint, None, &"a reason", at);
        }
    }
    let at = now + SHOWN_AFTER_MS + 8;
    let split = log(&a, |log| a.fleet.split(log, at).0).expect("the split shows");
    assert_eq!((split.since_ms, split.last_ms), (now, at));
    assert_eq!(split.others.len(), 8);
}

#[tokio::test(flavor = "multi_thread")]
async fn another_fleets_checkpoint_is_no_split() {
    let (a, _b, _c) = idle().await;
    let (other, _d, _e) = idle().await;
    let now = now_ms();
    other.ask(Ask::Checkpoint);
    let checkpoint = log(&other, |log| {
        sync::Checkpoint::encode_from_log(log).unwrap().unwrap().0
    });
    for at in [now, now + SHOWN_AFTER_MS] {
        let decoded = checkpoint.decode_full().unwrap();
        let refused = a
            .fleet
            .receive_with_checkpoint(Some(decoded), Vec::new(), at);
        assert_eq!(refused.unwrap(), 1);
    }
    let at = now + SHOWN_AFTER_MS;
    assert_eq!(log(&a, |log| a.fleet.split(log, at).0), None);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_forged_checkpoint_neither_shows_nor_hides_a_split() {
    let (a, b, _c) = idle().await;
    let (other, _d, _e) = idle().await;
    let now = now_ms();
    let later = now + SHOWN_AFTER_MS;
    for (node, seed) in [(&a, 60), (&b, 61), (&other, 62)] {
        add_host(node, seed);
        node.ask(Ask::Checkpoint);
    }
    let snapshot = |node: &Node| {
        log(node, |log| {
            let (checkpoint, _) = sync::Checkpoint::encode_from_log(log).unwrap().unwrap();
            checkpoint.decode_full().unwrap()
        })
    };
    // Refused for its state before its fleet or signature is looked at.
    let forge = |node: &Node| {
        let mut forged = snapshot(node);
        forged.state = snapshot(&a).state;
        forged
    };
    let offer = |checkpoint, at| {
        let refused = a
            .fleet
            .receive_with_checkpoint(Some(checkpoint), Vec::new(), at);
        assert_eq!(refused.unwrap(), 1);
    };
    let split = || log(&a, |log| a.fleet.split(log, later).0);
    for at in [now, later] {
        offer(forge(&b), at);
        offer(forge(&other), at);
    }
    assert_eq!(split(), None);

    for at in [now, later] {
        offer(snapshot(&b), at);
    }
    let real = split();
    assert!(real.is_some());
    offer(forge(&other), later);
    assert_eq!(split(), real);
}

#[tokio::test(flavor = "multi_thread")]
async fn operations_whose_history_never_comes_show_after_a_while() {
    let (a, b, _c) = idle().await;
    let now = now_ms();
    add_host(&a, 70);
    add_host(&a, 71);
    let orphan = log(&a, |log| log.get(&log.heads()[0]).unwrap().clone());
    b.fleet.receive(vec![orphan], now).unwrap();
    let since = |now| log(&b, |log| b.fleet.split(log, now).1);
    assert_eq!(since(now + 1), None);
    assert_eq!(since(now + SHOWN_AFTER_MS), Some(now));
    // Its history arrives.
    b.fleet.receive(a.ops(), now).unwrap();
    assert_eq!(since(now + SHOWN_AFTER_MS), None);
}

#[tokio::test(flavor = "multi_thread")]
async fn refusals_are_logged_once_an_hour_each_and_few_at_once() {
    let (a, _b, _c) = idle().await;
    let tracker = crate::fleet::split::Tracker::default();
    let ops = a.ops();
    let logs = |op: &Op, now| tracker.log(op, None, &"a reason", now);
    assert!(logs(&ops[0], 0));
    assert!(!logs(&ops[0], 60_000));
    assert!(logs(&ops[0], 60 * 60 * 1000));
    // Checkpoints no one has seen before share one budget.
    let now = 100 * 60 * 60 * 1000;
    let logged = (50..70)
        .map(|seed| {
            add_host(&a, seed);
            log(&a, |held| held.get(&held.heads()[0]).unwrap().clone())
        })
        .filter(|op| logs(op, now))
        .count();
    assert_eq!(logged, 8);
}

#[tokio::test(flavor = "multi_thread")]
async fn an_open_session_says_whether_the_logs_differ() {
    let (a, b, c) = three().await;
    for node in [&a, &b, &c] {
        tokio::spawn(crate::fleet::spread::run(node.fleet.clone()));
    }
    let level = |node: &Node| {
        let own = log(node, |log| digest(log.heads()));
        // Another digest differs once a peer said anything at all.
        node.fleet.peers.differ(&[0; 32]) && !node.fleet.peers.differ(&own)
    };
    until(30, || [&a, &b, &c].into_iter().all(level)).await;
    add_host(&b, 80);
    until(30, || [&a, &b, &c].into_iter().all(level)).await;
}
