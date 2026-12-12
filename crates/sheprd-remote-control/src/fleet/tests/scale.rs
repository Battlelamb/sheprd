//! A fleet at its largest, 32 computers each with its own daemon on one
//! loopback relay and no Sheprd anywhere: admitting past the 16 older
//! builds take waits for every computer to say it takes more, then every
//! change reaches all 32 through a tree of sessions kept open, at most 16
//! below each computer, rather than tunnels dialed for it.

use super::*;
use crate::control::fleet::{HostKind, LEGACY_MAX_COMPUTERS, MAX_COMPUTERS};
use std::time::Instant;

/// Seconds to wait for each step. With 32 daemons on one busy machine a
/// session can drop, which is noticed after a minute of silence and then
/// dialed again: long enough to recover from that more than once.
const RECOVERY: u64 = 300;

/// `by` admits `joiner`, as [`join`] does, or says why not.
fn admit(by: &Node, joiner: &Node) -> Result<()> {
    admit_at(by, joiner, crate::control::fleet::exchange::LEVEL)
}

/// The name `node` joins with.
fn name(node: &Node, fleet: &str) -> String {
    let Answer::Bundle { bundle, .. } = node.ask(Ask::Bundle {
        fleet: fleet.to_owned(),
    }) else {
        panic!("no bundle");
    };
    crate::control::fleet::Bundle::from_bytes(&sync::bytes(&bundle).unwrap())
        .unwrap()
        .name
}

/// [`admit`], for a joiner whose build said it runs `level`.
fn admit_at(by: &Node, joiner: &Node, level: u8) -> Result<()> {
    let fleet = by.view().fleet;
    let Answer::Bundle {
        bundle, signature, ..
    } = joiner.ask(Ask::Bundle { fleet })
    else {
        panic!("no bundle");
    };
    ask::answer(
        &by.state,
        &by.fleet,
        Ask::Admit {
            bundle,
            signature,
            method: crate::control::fleet::Method::Ssh,
            level,
        },
        now_ms(),
    )?;
    joiner.fleet.receive(by.ops(), now_ms()).unwrap();
    Ok(())
}

fn online(node: &Node) -> usize {
    node.view().online.len()
}

fn in_step(nodes: &[Node]) -> bool {
    let heads = nodes[0].view().heads;
    nodes.iter().all(|node| node.view().heads == heads)
}

fn dials(nodes: &[Node]) -> u64 {
    nodes.iter().map(|node| node.fleet.peers.dials()).sum()
}

async fn start(node: &mut Node) {
    node.start().await;
    tokio::spawn(crate::fleet::spread::run(node.fleet.clone()));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 8)]
async fn thirty_two_computers_stay_in_step_through_their_anchor() {
    // Every daemon here shares one address: the relay's limits per
    // address stand in for many machines' own. Its limits per route, the
    // anchor's, stay as relays run them.
    let limits = sheprd_relay::Limits {
        max_listeners_per_ip: 1024,
        max_connections_per_ip: 4096,
        max_sessions_per_ip: 4096,
        listens_per_minute: 10_000,
        connections_per_minute: 10_000,
        dials_per_minute: 10_000,
        auto_ban: false,
        ..sheprd_relay::Limits::default()
    };
    let (http, _, _) = crate::relay::tests::relay_with(sheprd_relay::Options {
        metrics: None,
        limits,
        ..sheprd_relay::Options::default()
    })
    .await;
    let mut nodes = Vec::new();
    for seed in 1..=u8::try_from(MAX_COMPUTERS).unwrap() {
        nodes.push(Node::new(http, seed).await);
    }
    assert_eq!(nodes[0].ask(Ask::Found), Answer::Done);
    for at in 1..LEGACY_MAX_COMPUTERS {
        admit(&nodes[0], &nodes[at]).unwrap();
    }
    for at in 1..LEGACY_MAX_COMPUTERS {
        let ops = nodes[0].ops();
        nodes[at].fleet.receive(ops, now_ms()).unwrap();
    }
    // No computer said yet what it runs: the 17th waits.
    let refused = admit(&nodes[0], &nodes[LEGACY_MAX_COMPUTERS]);
    assert!(matches!(refused, Err(Error::Outdated(_))), "{refused:?}");

    let started = Instant::now();
    for node in &mut nodes[..LEGACY_MAX_COMPUTERS] {
        start(node).await;
    }
    until(RECOVERY, || {
        nodes[..LEGACY_MAX_COMPUTERS]
            .iter()
            .all(|node| online(node) == LEGACY_MAX_COMPUTERS)
    })
    .await;
    let sixteen = started.elapsed();
    // Every computer in the fleet said it takes more, but a 17th on an
    // older build would refuse its own admission: it waits, named.
    let older = name(&nodes[LEGACY_MAX_COMPUTERS], &nodes[0].view().fleet);
    until(RECOVERY, || {
        matches!(
            admit_at(&nodes[0], &nodes[LEGACY_MAX_COMPUTERS], 0),
            Err(Error::Outdated(names)) if names == older
        )
    })
    .await;
    // Once every computer said it takes more, through its anchor, the
    // rest are admitted, each once the one before said so too.
    let grown = Instant::now();
    for at in LEGACY_MAX_COMPUTERS..MAX_COMPUTERS {
        until(RECOVERY, || admit(&nodes[0], &nodes[at]).is_ok()).await;
        start(&mut nodes[at]).await;
    }
    let admitted = grown.elapsed();
    let grown = Instant::now();
    // Settled: all online and in step, and no computer keeps more sessions
    // open than half a relay route holds.
    let most = || {
        nodes
            .iter()
            .map(|node| node.fleet.peers.followers())
            .max()
            .unwrap_or(0)
    };
    until(RECOVERY, || {
        nodes.iter().all(|node| online(node) == MAX_COMPUTERS)
            && in_step(&nodes)
            && most() <= crate::control::fleet::exchange::FANOUT
    })
    .await;
    let thirty_two = grown.elapsed();
    // On a loaded machine computers may still be moving to the one they
    // follow in the full tree, dialing it: wait until none dialed for longer
    // than each takes to look again, so only the changes' dials count.
    let mut quiet = (dials(&nodes), Instant::now());
    until(RECOVERY, || {
        let dialed = dials(&nodes);
        if dialed != quiet.0 {
            quiet = (dialed, Instant::now());
        }
        quiet.1.elapsed() > Duration::from_secs(20)
    })
    .await;
    let most = most();

    // Ten changes, each signed on another computer, all at once.
    let before = dials(&nodes);
    let view = nodes[0].view();
    let host = view
        .hosts
        .iter()
        .find(|host| host.kind == HostKind::Member)
        .unwrap()
        .id
        .clone();
    let changed = Instant::now();
    for at in 0..10 {
        let member = nodes[(at + 11) % MAX_COMPUTERS].me();
        assert_eq!(
            nodes[at].ask(Ask::Access {
                host: host.clone(),
                member,
                allow: at % 2 == 0,
            }),
            Answer::Done
        );
    }
    until(RECOVERY, || in_step(&nodes)).await;
    let spread = changed.elapsed();
    let dialed = dials(&nodes) - before;
    eprintln!(
        "16 computers online in {sixteen:?}; 16 more admitted one by one in {admitted:?}; 32 \
         online and in step {thirty_two:?} after the last joined; 10 changes on 10 computers reached all 32 in {spread:?} with {dialed} \
         tunnels dialed; at most {most} sessions open to one computer"
    );
    // The sessions kept open carry every change: nothing is dialed for
    // them, bar a session that happened to be reopening.
    assert!(dialed <= 4, "{dialed} tunnels dialed for 10 changes");
}
