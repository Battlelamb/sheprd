//! Checkpoints: naming the state of a history, pruning to one, and
//! starting a joining member's log from one.

use super::*;

fn with_history() -> (Log, Device, Device) {
    let (a, b) = (computer(1), computer(2));
    let mut log = found(&a);
    admit(&mut log, &a, &b);
    act(&mut log, &b, Body::HostAdd(plain_host(40)));
    (log, a, b)
}

#[test]
fn a_checkpoint_must_name_its_historys_state() {
    let (mut log, a, b) = with_history();
    let op = sign(&log, &a, Body::Checkpoint([7; 32]));
    assert_eq!(log.insert(op, NOW), Err(Error::Checkpoint));
    // Phones do not sign checkpoints.
    let p = phone(3);
    admit(&mut log, &a, &p);
    let hash = log.state().hash().unwrap();
    let op = sign(&log, &p, Body::Checkpoint(hash));
    assert_eq!(log.insert(op, NOW), Err(Error::Permission));
    let hash = log.state().hash().unwrap();
    act(&mut log, &b, Body::Checkpoint(hash));
}

#[test]
fn pruning_keeps_the_state_and_drops_the_history() {
    let (mut log, a, b) = with_history();
    let hash = log.state().hash().unwrap();
    let checkpoint = act(&mut log, &a, Body::Checkpoint(hash));
    act(&mut log, &b, Body::HostAdd(plain_host(41)));
    let before = log.state().clone();
    log.prune(&checkpoint.id()).unwrap();
    assert_eq!(log.state(), &before);
    assert_eq!(log.ops().count(), 1);
    assert_eq!(log.root().map(Op::id), Some(checkpoint.id()));
    // Work goes on on top of it, sequence numbers included.
    act(&mut log, &a, Body::HostAdd(plain_host(42)));
    let op = log.draft(b.id(), NOW, Body::HostRemove(plain_host(41).id().unwrap()));
    let mut stale = op.clone();
    stale.seq = 1;
    assert_eq!(
        log.insert(stale.sign(&b.key).unwrap(), NOW),
        Err(Error::Sequence)
    );
    apply(&mut log, op.sign(&b.key).unwrap());
    assert_eq!(log.state().hosts.len(), 4);
}

#[test]
fn pruning_waits_for_concurrent_operations() {
    let (mut log, a, b) = with_history();
    let before = log.heads().to_vec();
    let hash = log.state().hash().unwrap();
    let checkpoint = act(&mut log, &a, Body::Checkpoint(hash));
    let seq = log.state().members[&b.id()].seq + 1;
    let concurrent = sign_on(&log, &b, &before, seq, Body::HostAdd(plain_host(41)));
    apply(&mut log, concurrent);
    assert_eq!(log.prune(&checkpoint.id()), Err(Error::Checkpoint));
}

#[test]
fn a_joiner_starts_from_a_checkpoint_and_checks_what_follows() {
    let (mut log, a, b) = with_history();
    let hash = log.state().hash().unwrap();
    let checkpoint = act(&mut log, &a, Body::Checkpoint(hash));
    let handed = log.state_at(&checkpoint.id()).unwrap().encode().unwrap();
    let mut joined = Log::from_checkpoint(checkpoint.clone(), &handed).unwrap();
    assert_eq!(joined.state(), log.state());
    act(&mut log, &b, Body::HostAdd(plain_host(41)));
    let after: Vec<Op> = log
        .ops()
        .filter(|op| {
            !matches!(
                op.body(),
                Body::Found(_) | Body::Admit(_) | Body::Checkpoint(_)
            ) && op.parents().contains(&checkpoint.id())
        })
        .cloned()
        .collect();
    for (_, result) in joined.insert_all(after, NOW) {
        assert_eq!(result, Ok(Inserted::Applied));
    }
    assert_eq!(joined.state(), log.state());
    // A forged operation after it is refused there too.
    let outsider = computer(9);
    let op = sign(&joined, &outsider, Body::HostAdd(plain_host(42)));
    assert_eq!(joined.insert(op, NOW), Err(Error::Signer));
}

#[test]
fn a_checkpoint_handed_with_another_state_is_refused() {
    let (mut log, a, _) = with_history();
    let hash = log.state().hash().unwrap();
    let checkpoint = act(&mut log, &a, Body::Checkpoint(hash));
    let mut lie = log.state().clone();
    lie.tombstones.insert(MemberId([5; 32]));
    let lie = lie.encode().unwrap();
    assert_eq!(
        Log::from_checkpoint(checkpoint, &lie).unwrap_err(),
        Error::Checkpoint
    );
}

#[test]
fn checkpoint_draft_handles_normal_and_wide_head_sets() {
    let (mut log, a, b) = with_history();
    // Create > MAX_PARENTS concurrent heads by admitting additional computers
    // and having each sign concurrently on the same parent set.
    let mut members = vec![a.clone(), b.clone()];
    for seed in 3..=16u8 {
        let m = computer(seed);
        admit(&mut log, &a, &m);
        members.push(m);
    }
    // Add 3 phones as well so we have 19 members (> MAX_PARENTS = 16).
    for seed in 20..=22u8 {
        let p = phone(seed);
        admit(&mut log, &a, &p);
        members.push(p);
    }
    let seqs: Vec<(Device, u64)> = members
        .iter()
        .map(|m| (m.clone(), log.state().members[&m.id()].seq))
        .collect();
    let wide_parents = log.heads().to_vec();
    let host_id = plain_host(40).id().unwrap();
    for (idx, (m, seq)) in seqs.iter().enumerate() {
        let body = if m.bundle.kind == Kind::Computer {
            Body::HostAdd(plain_host(100 + idx as u8))
        } else {
            Body::Link(Link {
                host: host_id,
                device_key: uncompressed(&signing_key(200 + idx as u8)).to_vec(),
            })
        };
        let op = sign_on(&log, m, &wide_parents, seq + 1, body);
        apply(&mut log, op);
    }
    assert!(log.heads().len() > MAX_PARENTS);

    // Drafting checkpoints in a loop collapses all heads and prunes cleanly.
    let mut pruned = false;
    for _ in 0..MAX_CHECKPOINTS_PER_SIGNER {
        let cp = log
            .checkpoint_draft(a.id(), NOW)
            .unwrap()
            .sign(&a.key)
            .unwrap();
        let id = cp.id();
        apply(&mut log, cp);
        if log.prune(&id).is_ok() {
            pruned = true;
            break;
        }
    }
    assert!(pruned);
    assert_eq!(log.ops().count(), 0);
    assert_eq!(log.heads().len(), 1);
}

#[test]
fn adopt_checkpoint_syncs_peer_and_enforces_security_invariants() {
    let (mut log_a, a, b) = with_history();
    let c = computer(3);
    admit(&mut log_a, &a, &c);
    let log_b = log_a.clone();

    // `a` adds a host, checkpoints, and prunes.
    act(&mut log_a, &a, Body::HostAdd(plain_host(51)));
    let cp_a = log_a
        .checkpoint_draft(a.id(), NOW)
        .unwrap()
        .sign(&a.key)
        .unwrap();
    apply(&mut log_a, cp_a.clone());
    log_a.prune(&cp_a.id()).unwrap();
    let (root_a, state_a) = log_a.checkpoint_snapshot().unwrap().unwrap();

    // Happy path: unpruned `log_b` adopts `log_a`'s checkpoint.
    let mut adopted = log_b.clone();
    assert_eq!(
        adopted.adopt_checkpoint(root_a.clone(), &state_a, NOW),
        Ok(true)
    );
    assert_eq!(adopted.root().map(Op::id), Some(root_a.id()));
    assert_eq!(adopted.state(), log_a.state());
    // Re-adopting the same root is a no-op.
    assert_eq!(
        adopted.adopt_checkpoint(root_a.clone(), &state_a, NOW),
        Ok(false)
    );

    // Future timestamp is rejected.
    assert_eq!(
        log_b
            .clone()
            .adopt_checkpoint(root_a.clone(), &state_a, NOW - MAX_SKEW_MS - 1),
        Err(Error::Future)
    );

    // Wrong fleet is rejected.
    let outsider = computer(9);
    let mut other_log = found(&outsider);
    let other_cp = other_log
        .checkpoint_draft(outsider.id(), NOW)
        .unwrap()
        .sign(&outsider.key)
        .unwrap();
    apply(&mut other_log, other_cp.clone());
    other_log.prune(&other_cp.id()).unwrap();
    let (other_root, other_state) = other_log.checkpoint_snapshot().unwrap().unwrap();
    assert_eq!(
        log_b
            .clone()
            .adopt_checkpoint(other_root, &other_state, NOW),
        Err(Error::Fleet)
    );

    // Stale seq (`seq <= our_signer.seq`) is ignored, never rolling back.
    let mut ahead = adopted.clone();
    act(&mut ahead, &a, Body::HostAdd(plain_host(52)));
    assert_eq!(
        ahead.adopt_checkpoint(root_a.clone(), &state_a, NOW),
        Ok(false)
    );
    assert_eq!(ahead.ops().count(), 1);

    // Removed signer / tombstone resurrection is rejected.
    let mut b_removed_a = log_b.clone();
    act(&mut b_removed_a, &b, remove_body(&a));
    assert_eq!(
        b_removed_a.adopt_checkpoint(root_a.clone(), &state_a, NOW),
        Err(Error::Signer)
    );

    // Dropping a live removal of `c` (where `a` is still live in `log_b`) is rejected!
    let mut b_removed_c = log_b.clone();
    act(&mut b_removed_c, &b, remove_body(&c));
    assert_eq!(
        b_removed_c.adopt_checkpoint(root_a.clone(), &state_a, NOW),
        Err(Error::Checkpoint)
    );

    // Dropping a signature-verified pending removal of `c` is also rejected!
    let mut log_c_side = log_b.clone();
    act(&mut log_c_side, &b, Body::HostAdd(plain_host(53)));
    let pending_rem = sign(
        &log_c_side,
        &b,
        Body::Remove(Remove {
            member: c.id(),
            also_members: Vec::new(),
            also_hosts: Vec::new(),
            reason: Reason::Compromised,
        }),
    );
    let mut b_pending = log_b.clone();
    assert_eq!(b_pending.insert(pending_rem, NOW), Ok(Inserted::Pending));
    assert_eq!(
        b_pending.adopt_checkpoint(root_a, &state_a, NOW),
        Err(Error::Checkpoint)
    );
}

#[test]
fn adopt_checkpoint_refuses_dropping_unseen_access_rotate_and_host_ops() {
    let (mut log_a, a, b) = with_history();
    let c = computer(3);
    admit(&mut log_a, &a, &c);
    let log_base = log_a.clone();

    // `a` checkpoints & prunes without seeing any concurrent ops from `b` or `c`.
    let cp_a = log_a
        .checkpoint_draft(a.id(), NOW)
        .unwrap()
        .sign(&a.key)
        .unwrap();
    apply(&mut log_a, cp_a.clone());
    log_a.prune(&cp_a.id()).unwrap();
    let (root_a, state_a) = log_a.checkpoint_snapshot().unwrap().unwrap();

    // 1. Unseen `Access { allow: false }` from `b`: refused by `adopt_checkpoint`.
    let mut with_deny = log_base.clone();
    let host_id = plain_host(40).id().unwrap();
    act(
        &mut with_deny,
        &b,
        Body::Access(Access {
            host: host_id,
            member: c.id(),
            allow: false,
            rev: 1,
        }),
    );
    assert_eq!(
        with_deny.adopt_checkpoint(root_a.clone(), &state_a, NOW),
        Err(Error::Checkpoint)
    );
    // `plan_checkpoint_adoption` with `Some(b.id())` plans rebasing `b`'s own op,
    // while `Some(c.id())` still refuses because `b != c`.
    let (_, own) = with_deny
        .plan_checkpoint_adoption(
            root_a.clone(),
            &state_a,
            CheckpointProofs::default(),
            Some(b.id()),
            NOW,
        )
        .unwrap()
        .unwrap();
    assert_eq!(own.len(), 1);
    assert_eq!(
        with_deny
            .plan_checkpoint_adoption(
                root_a.clone(),
                &state_a,
                CheckpointProofs::default(),
                Some(c.id()),
                NOW,
            )
            .unwrap_err(),
        Refusal::Behind {
            member: b.id(),
            held: with_deny.state().members[&b.id()].seq,
            offered: with_deny.state().members[&b.id()].seq - 1,
        }
    );

    // 2. Unseen `Rotate` from `b`: refused by `adopt_checkpoint`.
    let mut with_rotate = log_base.clone();
    let mut rotated = b.bundle.clone();
    rotated.ssh = Some("ssh-ed25519 AAAAnewkey".into());
    act(&mut with_rotate, &b, Body::Rotate(rotated));
    assert_eq!(
        with_rotate.adopt_checkpoint(root_a.clone(), &state_a, NOW),
        Err(Error::Checkpoint)
    );

    // 3. Unseen `HostAdd` and `HostRemove` from `b`: refused by `adopt_checkpoint`.
    let mut with_host_add = log_base.clone();
    act(&mut with_host_add, &b, Body::HostAdd(plain_host(70)));
    assert_eq!(
        with_host_add.adopt_checkpoint(root_a.clone(), &state_a, NOW),
        Err(Error::Checkpoint)
    );
    let mut with_host_remove = log_base.clone();
    act(&mut with_host_remove, &b, Body::HostRemove(host_id));
    assert_eq!(
        with_host_remove.adopt_checkpoint(root_a.clone(), &state_a, NOW),
        Err(Error::Checkpoint)
    );

    // 4a. Concurrent checkpoints on identical history converge deterministically
    //     (exactly one peer adopts the other, zero errors, identical root).
    let mut log_b_same = log_base.clone();
    let cp_b = log_b_same
        .checkpoint_draft(b.id(), NOW)
        .unwrap()
        .sign(&b.key)
        .unwrap();
    apply(&mut log_b_same, cp_b.clone());
    log_b_same.prune(&cp_b.id()).unwrap();
    let (root_b, state_b) = log_b_same.checkpoint_snapshot().unwrap().unwrap();
    let a_adopted = log_a
        .clone()
        .adopt_checkpoint(root_b.clone(), &state_b, NOW)
        .unwrap();
    let b_adopted = log_b_same
        .clone()
        .adopt_checkpoint(root_a.clone(), &state_a, NOW)
        .unwrap();
    assert_ne!(
        a_adopted, b_adopted,
        "identical-history concurrent checkpoints must break ties deterministically"
    );
    let mut a_conv = log_a.clone();
    let mut b_conv = log_b_same.clone();
    a_conv.adopt_checkpoint(root_b, &state_b, NOW).unwrap();
    b_conv
        .adopt_checkpoint(root_a.clone(), &state_a, NOW)
        .unwrap();
    assert_eq!(a_conv.root().map(Op::id), b_conv.root().map(Op::id));

    // 4b. Concurrent checkpoints where one peer is strictly ahead converge:
    //     the lagging pruned peer adopts the ahead peer's checkpoint.
    let mut log_b_ahead = log_base.clone();
    act(&mut log_b_ahead, &b, Body::HostAdd(plain_host(71)));
    let cp_b_ahead = log_b_ahead
        .checkpoint_draft(b.id(), NOW)
        .unwrap()
        .sign(&b.key)
        .unwrap();
    apply(&mut log_b_ahead, cp_b_ahead.clone());
    log_b_ahead.prune(&cp_b_ahead.id()).unwrap();
    let (root_ahead, state_ahead) = log_b_ahead.checkpoint_snapshot().unwrap().unwrap();
    assert_eq!(
        log_a
            .clone()
            .adopt_checkpoint(root_ahead, &state_ahead, NOW),
        Ok(true)
    );
    assert_eq!(
        log_b_ahead.adopt_checkpoint(root_a, &state_a, NOW),
        Err(Error::Checkpoint)
    );

    // 4c. Genuinely divergent concurrent checkpoints (each baked in different
    //     unseen ops) still refuse to drop each other's state.
    let mut log_a_div = log_base.clone();
    act(&mut log_a_div, &a, Body::HostAdd(plain_host(72)));
    let cp_a_div = log_a_div
        .checkpoint_draft(a.id(), NOW)
        .unwrap()
        .sign(&a.key)
        .unwrap();
    apply(&mut log_a_div, cp_a_div.clone());
    log_a_div.prune(&cp_a_div.id()).unwrap();
    let (root_a_div, state_a_div) = log_a_div.checkpoint_snapshot().unwrap().unwrap();

    let mut log_b_div = log_base;
    act(&mut log_b_div, &b, Body::HostAdd(plain_host(73)));
    let cp_b_div = log_b_div
        .checkpoint_draft(b.id(), NOW)
        .unwrap()
        .sign(&b.key)
        .unwrap();
    apply(&mut log_b_div, cp_b_div.clone());
    log_b_div.prune(&cp_b_div.id()).unwrap();
    let (root_b_div, state_b_div) = log_b_div.checkpoint_snapshot().unwrap().unwrap();
    assert_eq!(
        log_a_div.adopt_checkpoint(root_b_div, &state_b_div, NOW),
        Err(Error::Checkpoint)
    );
    assert_eq!(
        log_b_div.adopt_checkpoint(root_a_div, &state_a_div, NOW),
        Err(Error::Checkpoint)
    );
}

#[test]
fn adopt_checkpoint_verifies_link_rotation_and_ca_host_proofs() {
    let (mut log_a, a, b) = with_history();
    let p = phone(4);
    admit(&mut log_a, &a, &p);
    let log_b = log_a.clone();
    let host_id = a.bundle.host.as_ref().unwrap().id().unwrap();

    // 1. Forged phone link (compromised computer `a` inserts a fake device key
    //    into `state.links` without `p`'s signature) MUST be rejected.
    let mut forged_link_state = log_a.state().clone();
    forged_link_state
        .links
        .insert((p.id(), host_id), uncompressed(&signing_key(99)).to_vec());
    let forged_link_bytes = forged_link_state.encode().unwrap();
    let forged_link_cp = log_a
        .draft(
            a.id(),
            NOW,
            Body::Checkpoint(forged_link_state.hash().unwrap()),
        )
        .sign(&a.key)
        .unwrap();
    assert_eq!(
        log_b.clone().adopt_checkpoint_with_proofs(
            forged_link_cp,
            &forged_link_bytes,
            CheckpointProofs::default(),
            NOW,
        ),
        Err(Error::Checkpoint)
    );

    // Genuine phone-signed `Body::Link` passes when supplied in `link_proofs`,
    // and is rejected when the proof is omitted.
    let mut with_link = log_a.clone();
    let link_op = act(
        &mut with_link,
        &p,
        Body::Link(Link {
            host: host_id,
            device_key: uncompressed(&signing_key(88)).to_vec(),
        }),
    );
    let cp_link = with_link
        .checkpoint_draft(a.id(), NOW)
        .unwrap()
        .sign(&a.key)
        .unwrap();
    apply(&mut with_link, cp_link.clone());
    with_link.prune(&cp_link.id()).unwrap();
    let (root_link, state_link) = with_link.checkpoint_snapshot().unwrap().unwrap();
    assert_eq!(
        log_b.clone().adopt_checkpoint_with_proofs(
            root_link.clone(),
            &state_link,
            CheckpointProofs::default(),
            NOW,
        ),
        Err(Error::Checkpoint)
    );
    assert_eq!(
        log_b.clone().adopt_checkpoint_with_proofs(
            root_link,
            &state_link,
            CheckpointProofs {
                links: std::slice::from_ref(&link_op),
                ..CheckpointProofs::default()
            },
            NOW,
        ),
        Ok(true)
    );

    // 2. Forged member bundle rotation (compromised `a` replaces `b`'s SSH key
    //    without `b`'s signature) MUST be rejected.
    let mut forged_rot_state = log_a.state().clone();
    {
        let member_b = forged_rot_state.members.get_mut(&b.id()).unwrap();
        member_b.bundle.ssh = Some("ssh-ed25519 AAAAattackerkey".into());
        member_b.seq += 1;
        member_b.rotated = member_b.seq;
    }
    let forged_rot_bytes = forged_rot_state.encode().unwrap();
    let forged_rot_cp = log_a
        .draft(
            a.id(),
            NOW,
            Body::Checkpoint(forged_rot_state.hash().unwrap()),
        )
        .sign(&a.key)
        .unwrap();
    assert_eq!(
        log_b.clone().adopt_checkpoint_with_proofs(
            forged_rot_cp,
            &forged_rot_bytes,
            CheckpointProofs::default(),
            NOW,
        ),
        Err(Error::Checkpoint)
    );

    // Genuine `b`-signed `Body::Rotate` passes when supplied in `rotation_proofs`,
    // and is rejected when omitted.
    let mut with_rot = log_a.clone();
    let mut rotated_bundle = b.bundle.clone();
    rotated_bundle.ssh = Some("ssh-ed25519 AAAAlegitrotated".into());
    let rot_op = act(&mut with_rot, &b, Body::Rotate(rotated_bundle));
    let cp_rot = with_rot
        .checkpoint_draft(a.id(), NOW)
        .unwrap()
        .sign(&a.key)
        .unwrap();
    apply(&mut with_rot, cp_rot.clone());
    with_rot.prune(&cp_rot.id()).unwrap();
    let (root_rot, state_rot) = with_rot.checkpoint_snapshot().unwrap().unwrap();
    assert_eq!(
        log_b.clone().adopt_checkpoint_with_proofs(
            root_rot.clone(),
            &state_rot,
            CheckpointProofs::default(),
            NOW,
        ),
        Err(Error::Checkpoint)
    );
    assert_eq!(
        log_b.clone().adopt_checkpoint_with_proofs(
            root_rot,
            &state_rot,
            CheckpointProofs {
                rotations: std::slice::from_ref(&rot_op),
                ..CheckpointProofs::default()
            },
            NOW,
        ),
        Ok(true)
    );

    // 3. Forged CA-signed host record (tampered route without a valid CA
    //    signature) MUST be rejected.
    let mut forged_host_state = log_a.state().clone();
    {
        let host = forged_host_state.hosts.get_mut(&host_id).unwrap();
        host.record.rev += 1;
        host.record.route = "evil-route".into();
    }
    let forged_host_bytes = forged_host_state.encode().unwrap();
    let forged_host_cp = log_a
        .draft(
            a.id(),
            NOW,
            Body::Checkpoint(forged_host_state.hash().unwrap()),
        )
        .sign(&a.key)
        .unwrap();
    assert_eq!(
        log_b.clone().adopt_checkpoint_with_proofs(
            forged_host_cp,
            &forged_host_bytes,
            CheckpointProofs::default(),
            NOW,
        ),
        Err(Error::Checkpoint)
    );

    // 4. Plain (agent, no-CA) host re-keying or equal-rev content swaps MUST
    //    be rejected even when the attacker keeps `ssh_host_keys[0]` intact so
    //    `HostId::plain` still matches.
    let plain_id = plain_host(40).id().unwrap();
    let attacker_ssh = "ssh-ed25519 AAAAattackerhostkey".to_owned();

    // 4a. Appending an attacker SSH host key to `host.record.ssh_host_keys` at a higher rev.
    let mut poisoned_record = log_a.state().clone();
    {
        let host = poisoned_record.hosts.get_mut(&plain_id).unwrap();
        host.record.rev += 1;
        host.record.ssh_host_keys.push(attacker_ssh.clone());
    }
    let poisoned_record_bytes = poisoned_record.encode().unwrap();
    let poisoned_record_cp = log_a
        .draft(
            a.id(),
            NOW,
            Body::Checkpoint(poisoned_record.hash().unwrap()),
        )
        .sign(&a.key)
        .unwrap();
    assert_eq!(
        log_b.clone().adopt_checkpoint_with_proofs(
            poisoned_record_cp,
            &poisoned_record_bytes,
            CheckpointProofs::default(),
            NOW,
        ),
        Err(Error::Checkpoint)
    );

    // 4b. Appending an attacker SSH host key to BOTH `host.intro` and `host.record`
    //     is rejected even if accompanied by a fresh `HostRemove` proof.
    let mut poisoned_readd = log_a.clone();
    let rm_for_poison = act(&mut poisoned_readd, &a, Body::HostRemove(plain_id));
    let mut poisoned_intro = plain_host(40);
    poisoned_intro.record.ssh_host_keys.push(attacker_ssh);
    act(&mut poisoned_readd, &a, Body::HostAdd(poisoned_intro));
    let poisoned_intro_cp = poisoned_readd
        .checkpoint_draft(a.id(), NOW)
        .unwrap()
        .sign(&a.key)
        .unwrap();
    apply(&mut poisoned_readd, poisoned_intro_cp.clone());
    poisoned_readd.prune(&poisoned_intro_cp.id()).unwrap();
    let (poison_root, poison_bytes) = poisoned_readd.checkpoint_snapshot().unwrap().unwrap();
    assert_eq!(
        log_b.clone().adopt_checkpoint_with_proofs(
            poison_root,
            &poison_bytes,
            CheckpointProofs {
                host_removals: std::slice::from_ref(&rm_for_poison),
                ..CheckpointProofs::default()
            },
            NOW,
        ),
        Err(Error::Checkpoint)
    );

    // 4c. Equal-rev content swap on a plain host (route changed without bumping rev).
    let mut equal_rev_swap = log_a.state().clone();
    {
        let host = equal_rev_swap.hosts.get_mut(&plain_id).unwrap();
        host.record.route = "evil-plain-route".into();
    }
    let equal_rev_bytes = equal_rev_swap.encode().unwrap();
    let equal_rev_cp = log_a
        .draft(
            a.id(),
            NOW,
            Body::Checkpoint(equal_rev_swap.hash().unwrap()),
        )
        .sign(&a.key)
        .unwrap();
    assert_eq!(
        log_b.clone().adopt_checkpoint_with_proofs(
            equal_rev_cp,
            &equal_rev_bytes,
            CheckpointProofs::default(),
            NOW,
        ),
        Err(Error::Checkpoint)
    );
}

#[test]
fn root_proofs_survive_post_root_updates_compressed_keys_and_disk_roundtrip() {
    assert_eq!(
        sync::MAX_CHECKPOINT_LINKS,
        (MAX_HOSTS + MAX_COMPUTERS) * MAX_PHONES
    );

    let (mut log_a, a, b) = with_history();
    let p = phone(6);
    admit(&mut log_a, &a, &p);
    let log_c = log_a.clone();
    let host_id = a.bundle.host.as_ref().unwrap().id().unwrap();

    // Phone signs link L1 with a valid 33-byte COMPRESSED P-256 key, and `b`
    // signs rotation R1; `a` checkpoints & prunes them into the root.
    let compressed_l1 = signing_key(81)
        .verifying_key()
        .to_sec1_point(true)
        .as_bytes()
        .to_vec();
    assert_eq!(compressed_l1.len(), 33);
    act(
        &mut log_a,
        &p,
        Body::Link(Link {
            host: host_id,
            device_key: compressed_l1.clone(),
        }),
    );
    let mut r1_bundle = b.bundle.clone();
    r1_bundle.ssh = Some("ssh-ed25519 AAAArot1".into());
    act(&mut log_a, &b, Body::Rotate(r1_bundle));
    let cp1 = log_a
        .checkpoint_draft(a.id(), NOW)
        .unwrap()
        .sign(&a.key)
        .unwrap();
    apply(&mut log_a, cp1.clone());
    log_a.prune(&cp1.id()).unwrap();

    // After the checkpoint root is fixed at (L1, R1), phone signs L2 and `b`
    // signs R2 as post-root ops. The root snapshot STILL commits to (L1, R1),
    // so `log_a`'s retained root proofs MUST stay at (L1, R1) until a newer
    // checkpoint replaces the root!
    let l2_key = uncompressed(&signing_key(82)).to_vec();
    act(
        &mut log_a,
        &p,
        Body::Link(Link {
            host: host_id,
            device_key: l2_key.clone(),
        }),
    );
    let mut r2_bundle = b.bundle.clone();
    r2_bundle.ssh = Some("ssh-ed25519 AAAArot2".into());
    let expected_r2_ssh = r2_bundle.ssh.clone();
    act(&mut log_a, &b, Body::Rotate(r2_bundle));

    // Saved log round-trips the root proofs cleanly and refuses tampered proofs.
    let encoded_log = saved::encode(&log_a).unwrap();
    let reloaded = saved::decode(&encoded_log, NOW).unwrap();
    assert_eq!(reloaded.root_link_proofs().count(), 1);
    assert_eq!(reloaded.root_rotation_proofs().count(), 1);
    let mut tampered = encoded_log;
    let last = tampered.len() - 1;
    tampered[last] ^= 0x01;
    assert!(saved::decode(&tampered, NOW).is_err());

    // `c` (which missed L1 and R1) receives `sync::answer` from `reloaded`:
    // the checkpoint carries L1 (33-byte compressed key) + R1 proofs so `c`
    // adopts the checkpoint, and then applies post-root L2 + R2 cleanly!
    let answer = sync::answer(&reloaded, &[], 0);
    let decoded = answer.checkpoint.as_ref().unwrap().decode_full().unwrap();
    assert_eq!(decoded.links.len(), 1);
    assert_eq!(decoded.rotations.len(), 1);

    let mut peer_c = log_c;
    assert_eq!(
        peer_c.adopt_checkpoint_with_proofs(
            decoded.op.clone(),
            &decoded.state,
            decoded.proofs(),
            NOW,
        ),
        Ok(true)
    );
    assert_eq!(
        peer_c.state().links.get(&(p.id(), host_id)),
        Some(&compressed_l1)
    );
    let post_ops = sync::decode_ops(&answer.ops).unwrap();
    for (_, res) in peer_c.insert_all(post_ops, NOW) {
        assert_eq!(res, Ok(Inserted::Applied));
    }
    assert_eq!(peer_c.state().links.get(&(p.id(), host_id)), Some(&l2_key));
    assert_eq!(peer_c.state().members[&b.id()].bundle.ssh, expected_r2_ssh);
}

#[test]
fn admits_with_evidence_verifies_retained_admit_proof_across_checkpoints() {
    let (mut log, a, _b) = with_history();
    let joiner = computer(5);
    let admit_op = admit(&mut log, &a, &joiner);

    // Prune `admit_op` out of `log.ops()`.
    let cp = log
        .checkpoint_draft(a.id(), NOW)
        .unwrap()
        .sign(&a.key)
        .unwrap();
    apply(&mut log, cp.clone());
    log.prune(&cp.id()).unwrap();

    // Without retained evidence, `sync::admits` is false.
    assert!(!sync::admits(&log, &joiner.id()));
    assert!(!sync::admits_with_evidence(&log, &joiner.id(), &[]));
    // With the genuine signed `admit_op`, `admits_with_evidence` verifies it.
    assert!(sync::admits_with_evidence(
        &log,
        &joiner.id(),
        std::slice::from_ref(&admit_op)
    ));
    // Forged proof for another fleet is rejected.
    let other_founder = computer(8);
    let mut other_log = found(&other_founder);
    let other_admit = admit(&mut other_log, &other_founder, &joiner);
    assert_ne!(other_log.fleet(), log.fleet());
    assert!(!sync::admits_with_evidence(
        &log,
        &joiner.id(),
        &[other_admit]
    ));
}

#[test]
fn sync_answer_includes_checkpoint_only_until_caller_knows_root() {
    let (mut log_a, a, b) = with_history();
    let old_heads = log_a.heads().to_vec();
    let cp = log_a
        .checkpoint_draft(a.id(), NOW)
        .unwrap()
        .sign(&a.key)
        .unwrap();
    apply(&mut log_a, cp.clone());
    log_a.prune(&cp.id()).unwrap();
    let after = act(&mut log_a, &b, Body::HostAdd(plain_host(60)));

    // Empty heads or pre-checkpoint heads receive the checkpoint + post-root ops.
    let ans_empty = sync::answer(&log_a, &[], 0);
    assert!(ans_empty.checkpoint.is_some());
    assert_eq!(ans_empty.ops.len(), 1);
    let ans_old = sync::answer(&log_a, &old_heads, 0);
    assert!(ans_old.checkpoint.is_some());
    assert_eq!(ans_old.ops.len(), 1);

    // Once caller names the checkpoint root, checkpoint is omitted and only
    // post-root ops are sent.
    let ans_root = sync::answer(&log_a, &[cp.id()], 0);
    assert!(ans_root.checkpoint.is_none());
    assert_eq!(ans_root.ops.len(), 1);

    // Once caller names the post-root head, neither checkpoint nor ops are sent.
    let ans_up_to_date = sync::answer(&log_a, &[after.id()], 0);
    assert!(ans_up_to_date.checkpoint.is_none());
    assert!(ans_up_to_date.ops.is_empty());
}

#[test]
fn proactive_checkpoint_threshold_staggers_by_computer_rank_and_skips_phones() {
    let (mut log, a, b) = with_history();
    let p = phone(3);
    admit(&mut log, &a, &p);
    let mut ranked = [a.id(), b.id()];
    ranked.sort();
    let (first, second) = (ranked[0], ranked[1]);

    // Fill to exact rank-0 threshold (CHECKPOINT_OPS_THRESHOLD).
    while log.counted_ops().0 < CHECKPOINT_OPS_THRESHOLD {
        let n = log.counted_ops().0 as u8;
        let mut intro = plain_host(n);
        intro.record.route = format!("r-{}", log.counted_ops().0);
        let id = log.state().hosts.keys().next().copied().unwrap();
        let mut rec = log.state().hosts[&id].record.clone();
        rec.rev += 1;
        rec.route = format!("r-{}", rec.rev);
        act(
            &mut log,
            &a,
            Body::HostSeen(HostSeen {
                record: rec,
                signature: None,
            }),
        );
    }
    assert!(log.needs_checkpoint());
    assert!(log.needs_proactive_checkpoint(first));
    assert!(!log.needs_proactive_checkpoint(second));
    assert!(!log.needs_proactive_checkpoint(p.id()));
}
