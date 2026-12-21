//! Where a daemon sits in the tree of computers, and whom it syncs.

use super::*;
use exchange::FANOUT;

fn member(seed: u8) -> MemberId {
    MemberId([seed; 32])
}

fn record() -> Record {
    Record {
        computer: String::new(),
        identity: String::new(),
        relays: Vec::new(),
        route: String::new(),
        fleet: true,
        host: None,
        opening: true,
        direct: Vec::new(),
    }
}

/// A fleet of `count` computers, `me` among them, all at `digest`.
fn fleet_of(me: MemberId, count: u8, digest: u8) -> Plan {
    Plan {
        fleet: FleetId([9; 32]),
        digest: [digest; 32],
        peers: (1..=count)
            .map(member)
            .filter(|peer| *peer != me)
            .map(|peer| (peer, record()))
            .collect(),
    }
}

/// The fleet's computers in rank order.
fn order(count: u8) -> Vec<MemberId> {
    exchange::rank(FleetId([9; 32]), (1..=count).map(member))
}

/// Everyone synced at `digest`.
fn synced(plan: &Plan, digest: u8) -> Shared {
    Shared {
        synced: plan
            .peers
            .keys()
            .map(|peer| (*peer, [digest; 32]))
            .collect(),
        ..Shared::default()
    }
}

fn all(_: &MemberId) -> bool {
    true
}

#[test]
fn a_member_tells_only_the_one_it_follows_of_a_change() {
    let now = Instant::now();
    let order = order(20);
    let me = order[5];
    let plan = fleet_of(me, 20, 2);
    let (place, picked) = targets(me, &plan, &synced(&plan, 1), all, all, false, now);
    assert_eq!(place.anchor, Some(order[0]));
    assert_eq!(place.parent, Some(order[0]));
    assert!(place.children.is_empty());
    assert_eq!(picked, vec![order[0]]);
    // Nothing moved and no refresh due: nothing at all.
    let shared = synced(&plan, 2);
    assert!(
        targets(me, &plan, &shared, all, all, false, now)
            .1
            .is_empty()
    );
    // Its refresh comes round: the one it follows alone.
    assert_eq!(
        targets(me, &plan, &shared, all, all, true, now).1,
        vec![order[0]]
    );
}

#[test]
fn past_the_fanout_computers_follow_those_below_the_anchor() {
    let now = Instant::now();
    let order = order(40);
    // The anchor keeps the first FANOUT; the next follow the second.
    let me = order[0];
    let plan = fleet_of(me, 40, 2);
    let (place, picked) = targets(me, &plan, &synced(&plan, 1), all, all, false, now);
    assert_eq!(place.parent, None);
    assert_eq!(place.children, order[1..=FANOUT].to_vec());
    assert_eq!(picked.len(), FANOUT);
    let me = order[FANOUT + 1];
    let plan = fleet_of(me, 40, 2);
    let (place, _) = targets(me, &plan, &synced(&plan, 1), all, all, false, now);
    assert_eq!(place.parent, Some(order[1]));
    let me = order[1];
    let plan = fleet_of(me, 40, 2);
    let (place, picked) = targets(me, &plan, &synced(&plan, 1), all, all, false, now);
    assert_eq!(place.parent, Some(order[0]));
    assert_eq!(place.children, order[FANOUT + 1..=2 * FANOUT].to_vec());
    // It tells those that follow it and the one it follows.
    assert_eq!(picked.len(), FANOUT + 1);
}

#[test]
fn every_computer_but_the_anchor_follows_one_ranked_ahead() {
    for count in [2, 17, 33, 100, 255] {
        let order = order(count);
        let mut followers: BTreeMap<MemberId, usize> = BTreeMap::new();
        for (index, me) in order.iter().enumerate() {
            match exchange::parent(&order, *me, all) {
                None => assert_eq!(index, 0),
                Some(parent) => {
                    let above = order.iter().position(|entry| *entry == parent).unwrap();
                    assert!(above < index);
                    *followers.entry(parent).or_default() += 1;
                    assert!(exchange::children(&order, parent).contains(me));
                }
            }
        }
        assert!(followers.values().all(|count| *count <= FANOUT));
    }
}

#[test]
fn a_computer_that_went_hands_over_to_the_next() {
    let now = Instant::now();
    let order = order(20);
    let gone = order[0];
    let reach = |peer: &MemberId| *peer != gone;
    let me = order[1];
    let plan = fleet_of(me, 20, 2);
    let (place, picked) = targets(me, &plan, &synced(&plan, 1), reach, all, false, now);
    assert_eq!(place.anchor, Some(me));
    assert_eq!(place.parent, None);
    // It keeps its own place in the tree: those right below it.
    assert_eq!(picked, order[FANOUT + 1..20].to_vec());
    // A computer below the one that went follows the nearest above it.
    let below = order[FANOUT + 1];
    assert_eq!(exchange::parent(&order, below, reach), Some(me));
    let me = order[4];
    let plan = fleet_of(me, 20, 2);
    let (place, _) = targets(me, &plan, &synced(&plan, 1), reach, all, false, now);
    assert_eq!(place.parent, Some(order[1]));
}

#[test]
fn a_dial_running_moves_no_one_in_the_tree() {
    let now = Instant::now();
    let order = order(20);
    let me = order[5];
    let plan = fleet_of(me, 20, 2);
    let busy = |peer: &MemberId| *peer != order[0];
    let (place, picked) = targets(me, &plan, &synced(&plan, 1), all, busy, false, now);
    assert_eq!(place.parent, Some(order[0]));
    assert!(picked.is_empty());
}

#[test]
fn a_member_handed_a_change_by_another_passes_it_on_for_a_while() {
    let now = Instant::now();
    let me = order(6)[3];
    let plan = fleet_of(me, 6, 2);
    let mut shared = synced(&plan, 1);
    shared.serving_until = Some(now + Duration::from_secs(60));
    assert_eq!(targets(me, &plan, &shared, all, all, false, now).1.len(), 5);
    // Those connected to the tree get it through the tree.
    let parent = exchange::parent(&order(6), me, all).unwrap();
    shared.roster = Some((parent, vec![(order(6)[0], 1), (order(6)[5], 1)]));
    let picked = targets(me, &plan, &shared, all, all, false, now).1;
    assert_eq!(picked.len(), 3, "{picked:?}");
    shared.serving_until = Some(now - Duration::from_secs(1));
    assert_eq!(targets(me, &plan, &shared, all, all, false, now).1.len(), 1);
}

#[test]
fn a_session_open_stands_for_a_sync() {
    let now = Instant::now();
    let order = order(6);
    let me = order[0];
    let plan = fleet_of(me, 6, 2);
    let mut shared = synced(&plan, 1);
    shared.streams.insert(
        order[1],
        follow::Stream {
            id: 0,
            outbound: false,
        },
    );
    let (_, picked) = targets(me, &plan, &shared, all, all, false, now);
    assert_eq!(picked.len(), 4);
    assert!(!picked.contains(&order[1]));
}

#[test]
fn a_fleet_alone_syncs_no_one() {
    let me = member(1);
    let plan = fleet_of(me, 1, 2);
    let (place, picked) = targets(
        me,
        &plan,
        &Shared::default(),
        all,
        all,
        true,
        Instant::now(),
    );
    assert_eq!(place.anchor, Some(me));
    assert!(picked.is_empty());
}

#[test]
fn presence_climbs_the_tree_and_comes_back_down() {
    let peers = Peers::default();
    let (me, up, child, grandchild) = (member(1), member(2), member(3), member(4));
    peers.shared().streams.insert(
        child,
        follow::Stream {
            id: 1,
            outbound: false,
        },
    );
    peers.shared().streams.insert(
        up,
        follow::Stream {
            id: 2,
            outbound: true,
        },
    );
    peers.take_below(child, vec![(child, 1), (grandchild, 1)]);
    // Up: itself and those connected through it, not the one above.
    let below: Vec<MemberId> = peers.below_me(me).into_iter().map(|(id, _)| id).collect();
    assert_eq!(below, vec![me, child, grandchild]);
    peers.take_roster(up, vec![(up, 1), (member(5), 1)]);
    assert_eq!(peers.online(me).len(), 5);
    // What others say never lowers what was heard.
    peers.heard(member(5), 1);
    peers.take_roster(up, vec![(member(5), 0)]);
    assert!(peers.behind([member(5), child, grandchild]).is_empty());
    assert_eq!(peers.behind([member(6)]), vec![member(6)]);
}

#[test]
fn a_computer_that_went_moves_only_those_below_it() {
    let order = order(60);
    let gone = order[2];
    let reach = |peer: &MemberId| *peer != gone;
    for (index, me) in order.iter().enumerate().skip(1) {
        let before = exchange::parent(&order, *me, all);
        let after = exchange::parent(&order, *me, reach);
        if before == Some(gone) {
            // Up one: to the anchor.
            assert_eq!(after, Some(order[0]), "{index}");
        } else {
            assert_eq!(after, before, "{index}");
        }
    }
}

#[test]
fn peers_tracks_anchor_parent_and_active_relays() {
    let peers = Peers::default();
    let anchor = member(1);
    let parent = member(2);
    let child = member(4);
    let stale = member(3);
    {
        let mut shared = peers.shared();
        shared.anchor = Some(anchor);
        shared.parent = Some(parent);
        shared.streams.insert(
            parent,
            follow::Stream {
                id: 1,
                outbound: true,
            },
        );
        shared.streams.insert(
            child,
            follow::Stream {
                id: 2,
                outbound: false,
            },
        );
        shared.active_relays.insert(
            stale,
            (
                "https://old.sheprd.org".into(),
                Instant::now() - Duration::from_secs(120),
            ),
        );
    }
    peers.record_relay(parent, "https://us-west.sheprd.org".into());
    peers.record_relay(anchor, String::new());

    assert_eq!(peers.anchor(), Some(anchor));
    assert_eq!(peers.parent(), Some(parent));
    assert_eq!(peers.follower_ids(), vec![child]);
    let active = peers.active_relays(Duration::from_secs(60));
    assert_eq!(
        active.get(&parent).map(String::as_str),
        Some("https://us-west.sheprd.org")
    );
    assert!(!active.contains_key(&anchor));
    assert!(!active.contains_key(&stale));
}
