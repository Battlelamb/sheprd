//! Relay and host-key ordering changes do not count as a moved self-record.

use crate::control::fleet::{HostId, SelfRecord};
use crate::fleet::me;

fn sample_record() -> SelfRecord {
    SelfRecord {
        host: HostId([1; 32]),
        rev: 1,
        route: "route-a".into(),
        relays: vec![
            "https://sfo3.relay.sheprd.org".into(),
            "https://ams3.relay.sheprd.org".into(),
        ],
        identity: "id-a".into(),
        direct: Vec::new(),
        ssh_host_keys: vec!["ssh-ed25519 AAAA".into(), "ecdsa-sha2-nistp256 BBBB".into()],
        signed_ms: 1,
    }
}

#[test]
fn reordered_relays_or_host_keys_do_not_count_as_moved() {
    let held = sample_record();
    let mut reordered = held.clone();
    reordered.relays.reverse();
    reordered.ssh_host_keys.reverse();
    assert!(!me::moved(&held, &reordered));
}

#[test]
fn added_removed_or_changed_fields_count_as_moved() {
    let held = sample_record();

    let mut added_relay = held.clone();
    added_relay
        .relays
        .push("https://fra1.relay.sheprd.org".into());
    assert!(me::moved(&held, &added_relay));

    let mut removed_relay = held.clone();
    removed_relay.relays.pop();
    assert!(me::moved(&held, &removed_relay));

    let mut changed_route = held.clone();
    changed_route.route = "route-b".into();
    assert!(me::moved(&held, &changed_route));

    let mut changed_identity = held.clone();
    changed_identity.identity = "id-b".into();
    assert!(me::moved(&held, &changed_identity));

    let mut changed_key = held.clone();
    changed_key.ssh_host_keys = vec!["ssh-ed25519 CCCC".into()];
    assert!(me::moved(&held, &changed_key));
}

#[test]
fn new_local_addresses_count_as_moved_but_reordered_ones_do_not() {
    let mut held = sample_record();
    held.direct = vec!["192.168.1.20:4443".into(), "[fd12::20]:4443".into()];
    let mut reordered = held.clone();
    reordered.direct.reverse();
    assert!(!me::moved(&held, &reordered));
    let mut joined_another_network = held.clone();
    joined_another_network.direct = vec!["10.0.0.20:4443".into()];
    assert!(me::moved(&held, &joined_another_network));
    let mut left_the_network = held.clone();
    left_the_network.direct.clear();
    assert!(me::moved(&held, &left_the_network));
}
