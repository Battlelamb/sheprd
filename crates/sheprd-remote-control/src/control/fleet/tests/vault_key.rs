//! Vault recipient keys: published by each member itself, exactly 1,216
//! bytes, gone with a removed member, and invisible in the bytes of every
//! state and bundle that holds none.

use super::*;

fn key_bytes(seed: u8) -> Vec<u8> {
    vec![seed; VAULT_KEY_LEN]
}

fn vault(log: &Log, by: &Device, seed: u8, rev: u64) -> Body {
    Body::VaultKey(VaultKey::sign(&log.fleet(), &by.id(), key_bytes(seed), rev, &by.key).unwrap())
}

fn pair() -> (Log, Device, Device) {
    let (a, p) = (computer(1), phone(2));
    let mut log = found(&a);
    admit(&mut log, &a, &p);
    (log, a, p)
}

#[test]
fn a_member_publishes_its_own_vault_key() {
    let (mut log, a, p) = pair();
    let body = vault(&log, &p, 7, 1);
    act(&mut log, &p, body);
    let body = vault(&log, &a, 8, 1);
    act(&mut log, &a, body);
    let keys = &log.state().vault_keys;
    assert_eq!(keys[&p.id()].key, key_bytes(7));
    assert_eq!(keys[&a.id()].key, key_bytes(8));
    assert_eq!(keys[&p.id()].mlkem().len(), VAULT_MLKEM_KEY_LEN);
    assert_eq!(keys[&p.id()].x25519().len(), VAULT_X25519_KEY_LEN);
    // A newer one replaces it; an older rev does not.
    let body = vault(&log, &p, 9, 2);
    act(&mut log, &p, body);
    let body = vault(&log, &p, 10, 1);
    act(&mut log, &p, body);
    assert_eq!(log.state().vault_keys[&p.id()].key, key_bytes(9));
    // Every member folds the same.
    assert_eq!(copy(&log).state(), log.state());
}

#[test]
fn a_member_cannot_publish_a_key_for_another() {
    let (mut log, a, p) = pair();
    // Signed by a, carried by p.
    let forged = VaultKey::sign(&log.fleet(), &p.id(), key_bytes(7), 1, &a.key).unwrap();
    let op = sign(&log, &p, Body::VaultKey(forged));
    assert_eq!(log.insert(op, NOW), Err(Error::Signature));
    // Signed by p for itself, carried by a, names a instead.
    let other = VaultKey::sign(&log.fleet(), &p.id(), key_bytes(7), 1, &p.key).unwrap();
    let op = sign(&log, &a, Body::VaultKey(other));
    assert_eq!(log.insert(op, NOW), Err(Error::Signature));
    assert!(log.state().vault_keys.is_empty());
}

#[test]
fn a_vault_key_is_exactly_1216_bytes() {
    let (log, _, p) = pair();
    let fleet = log.fleet();
    for len in [0, 32, 1184, VAULT_KEY_LEN - 1, VAULT_KEY_LEN + 1, 4096] {
        assert_eq!(
            VaultKey::sign(&fleet, &p.id(), vec![7; len], 1, &p.key).map(|_| ()),
            Err(Error::Bounds),
            "{len}"
        );
    }
    // An all-zero half is no key.
    let mut zero_x25519 = key_bytes(7);
    zero_x25519[VAULT_MLKEM_KEY_LEN..].fill(0);
    assert_eq!(check_vault_key(&zero_x25519), Err(Error::Invalid));
    assert_eq!(
        check_vault_key(&vec![0; VAULT_KEY_LEN]),
        Err(Error::Invalid)
    );
    assert_eq!(check_vault_key(&key_bytes(7)), Ok(()));
    // An operation whose key was cut short does not decode.
    let op = sign(&log, &p, vault(&log, &p, 7, 1));
    let bytes = op.encode();
    let short = [&bytes[..bytes.len() - 64 - 41], &bytes[bytes.len() - 64..]].concat();
    assert!(Op::decode(&short).is_err());
    assert_eq!(Op::decode(&bytes).unwrap(), op);
}

#[test]
fn removing_a_member_drops_its_vault_key_at_once() {
    let (mut log, a, p) = pair();
    let q = phone(3);
    admit(&mut log, &a, &q);
    let body = vault(&log, &p, 7, 1);
    act(&mut log, &p, body);
    let body = vault(&log, &q, 8, 1);
    act(&mut log, &q, body);
    act(&mut log, &a, remove_body(&p));
    let keys = &log.state().vault_keys;
    assert!(!keys.contains_key(&p.id()));
    assert!(keys.contains_key(&q.id()));
    // And it cannot publish one again.
    let op = sign(&log, &p, vault(&log, &p, 9, 2));
    assert_eq!(log.insert(op, NOW), Err(Error::Signer));
}

#[test]
fn a_key_concurrent_with_its_members_removal_is_void() {
    let (mut log, a, p) = pair();
    let before = log.heads().to_vec();
    let seq = log.state().members[&p.id()].seq + 1;
    let published = sign_on(&log, &p, &before, seq, vault(&log, &p, 7, 1));
    act(&mut log, &a, remove_body(&p));
    apply(&mut log, published);
    assert!(log.state().vault_keys.is_empty());
}

#[test]
fn states_and_bundles_without_keys_keep_their_bytes() {
    let (mut log, a, p) = pair();
    act(&mut log, &a, Body::HostAdd(plain_host(40)));
    let before = log.state().encode().unwrap();
    // No trailing section at all: what builds before level 4 read.
    assert_eq!(State::decode(&before).unwrap(), *log.state());
    let bundle = p.bundle.to_bytes().unwrap();
    let body = vault(&log, &p, 7, 1);
    act(&mut log, &p, body);
    let after = log.state().encode().unwrap();
    // The same state without keys is a prefix: one section at the end.
    let mut without = log.state().clone();
    without.vault_keys.clear();
    let prefix = without.encode().unwrap();
    assert!(after.starts_with(&prefix));
    assert_eq!(after[prefix.len()], 1);
    assert_eq!(State::decode(&after).unwrap(), *log.state());
    // A bundle does not carry it.
    assert_eq!(
        log.state().members[&p.id()].bundle.to_bytes().unwrap(),
        bundle
    );
    // An empty section, or an unknown one, is not canonical.
    let mut empty = before.clone();
    empty.extend_from_slice(&[1, 0, 0]);
    assert_eq!(State::decode(&empty), Err(Error::Encoding));
    let mut unknown = before.clone();
    unknown.push(2);
    assert_eq!(State::decode(&unknown), Err(Error::Encoding));
}

#[test]
fn a_state_holding_a_key_for_a_non_member_is_refused() {
    let (mut log, a, p) = pair();
    let body = vault(&log, &p, 7, 1);
    act(&mut log, &p, body);
    let mut state = log.state().clone();
    let record = state.vault_keys.remove(&p.id()).unwrap();
    state.vault_keys.insert(computer(9).id(), record);
    let bytes = state.encode().unwrap();
    assert_eq!(State::decode(&bytes), Err(Error::Invalid));
    let _ = a;
}

#[test]
fn the_exchange_level_reads_vault_keys() {
    assert_eq!(crate::control::fleet::exchange::LEVEL, VAULT_KEY_LEVEL);
    const { assert!(VAULT_KEY_LEVEL > crate::control::fleet::exchange::LARGE_FLEET_LEVEL) };
}

#[test]
fn a_checkpoint_carries_keys_and_cannot_forge_one() {
    let (mut log, a, p) = pair();
    let body = vault(&log, &p, 7, 1);
    act(&mut log, &p, body);
    let mut peer = copy(&log);
    // A genuine checkpoint adopts, keys included.
    let hash = log.state().hash().unwrap();
    let checkpoint = act(&mut log, &a, Body::Checkpoint(hash));
    let bytes = log.state_at(&checkpoint.id()).unwrap().encode().unwrap();
    let mut fresh = Log::from_checkpoint(checkpoint.clone(), &bytes).unwrap();
    assert_eq!(fresh.state().vault_keys, log.state().vault_keys);
    assert_eq!(fresh.adopt_checkpoint(checkpoint, &bytes, NOW), Ok(false));
    // A checkpoint signer swapping in a key of its own for p is refused.
    let mut forged = peer.state().clone();
    forged.vault_keys.insert(
        p.id(),
        VaultKey::sign(&peer.fleet(), &p.id(), key_bytes(66), 2, &a.key).unwrap(),
    );
    let op = sign(&peer, &a, Body::Checkpoint(forged.hash().unwrap()));
    let forged_bytes = forged.encode().unwrap();
    assert!(peer.adopt_checkpoint(op, &forged_bytes, NOW).is_err());
    assert_eq!(peer.state().vault_keys[&p.id()].key, key_bytes(7));
}
