use super::sync::upsert;
use crate::vault::{
    Applied, DeliveryRecord, DeliverySet, DeliveryState, DeliveryTarget, EntryUpdate, Member,
    ProposalReason, ReceiptVerifier, Rejection, Replica, Resync, Revocation, Role, Route, Scope,
    SeqOutcome, SequenceTracker, SyncMode, TOMBSTONE_TTL_SECS, UpdateBody, Version, VersionTree,
    resync_needed, route_update,
};

fn v(counter: u64, member: &str) -> Version {
    Version {
        counter,
        member: member.to_owned(),
    }
}

fn member(id: &str, role: Role) -> Member {
    Member {
        id: id.to_owned(),
        role,
    }
}

fn scoped(mut update: EntryUpdate, scope: Scope) -> EntryUpdate {
    if let UpdateBody::Upsert { scope: held, .. } = &mut update.body {
        *held = scope;
    }
    update
}

/// From version 1, phone A edits twice and phone B once.
fn plan_example() -> Vec<EntryUpdate> {
    vec![
        upsert("e", 1, "a", None, "v1"),
        upsert("e", 2, "a", Some(v(1, "a")), "a2"),
        upsert("e", 3, "a", Some(v(2, "a")), "a3"),
        upsert("e", 2, "b", Some(v(1, "a")), "b2"),
    ]
}

#[test]
fn every_arrival_order_converges_on_the_same_head() {
    let updates = plan_example();
    let orders: [[usize; 4]; 6] = [
        [0, 1, 2, 3],
        [3, 2, 1, 0],
        [2, 0, 3, 1],
        [1, 3, 0, 2],
        [3, 0, 2, 1],
        [2, 1, 3, 0],
    ];
    for order in orders {
        let mut tree = VersionTree::default();
        for index in order {
            tree.insert(updates[index].clone()).unwrap();
        }
        assert_eq!(tree.len(), 4, "{order:?}");
        assert_eq!(tree.winner().unwrap().version, v(3, "a"), "{order:?}");
        let losers: Vec<_> = tree
            .losing_heads()
            .iter()
            .map(|u| u.version.clone())
            .collect();
        assert_eq!(losers, vec![v(2, "b")], "{order:?}");
    }
}

#[test]
fn out_of_order_child_waits_for_its_parent() {
    let mut tree = VersionTree::default();
    assert_eq!(
        tree.insert(upsert("e", 2, "a", Some(v(1, "a")), "x")),
        Ok(Applied::Waiting)
    );
    assert!(tree.winner().is_none());
    assert_eq!(
        tree.insert(upsert("e", 1, "a", None, "x")),
        Ok(Applied::Applied)
    );
    assert_eq!(tree.winner().unwrap().version, v(2, "a"));
}

#[test]
fn counter_skips_and_equivocation_are_refused() {
    let mut tree = VersionTree::default();
    tree.insert(upsert("e", 1, "a", None, "x")).unwrap();
    assert_eq!(
        tree.insert(upsert("e", 9, "a", Some(v(1, "a")), "x")),
        Err(Rejection::CounterSkip)
    );
    assert_eq!(
        tree.insert(upsert("e", 5, "a", None, "x")),
        Err(Rejection::CounterSkip)
    );
    assert_eq!(
        tree.insert(upsert("e", 1, "a", None, "x")),
        Ok(Applied::Duplicate)
    );
    assert_eq!(
        tree.insert(upsert("e", 1, "a", None, "y")),
        Err(Rejection::Equivocation)
    );
}

#[test]
fn role_rules() {
    let phone = member("phone", Role::Phone);
    let mac = member("mac", Role::Desktop);
    let vm = member("vm", Role::Headless);
    let mut on_mac = Replica::new(mac.clone());

    // Headless computers write nothing.
    assert_eq!(
        on_mac.apply(&vm, upsert("e", 1, "vm", None, "x")),
        Err(Rejection::HeadlessWriter)
    );
    // A version must be written by its sender.
    assert_eq!(
        on_mac.apply(&phone, upsert("e", 1, "mac", None, "x")),
        Err(Rejection::AuthorMismatch)
    );
    // A desktop cannot write an entry that covers other computers.
    let wide = upsert("e", 1, "mac", None, "x");
    let mut on_phone = Replica::new(phone.clone());
    assert_eq!(on_phone.apply(&mac, wide), Err(Rejection::DesktopScope));
    // Nor change one a phone scoped wider.
    on_phone
        .apply(&phone, upsert("w", 1, "phone", None, "x"))
        .unwrap();
    let narrowing = scoped(
        upsert("w", 2, "mac", Some(v(1, "phone")), "y"),
        Scope::only("mac"),
    );
    assert_eq!(
        on_phone.apply(&mac, narrowing),
        Err(Rejection::DesktopScope)
    );

    // Its own entries reach phones as proposals that wait for a tap.
    let own = scoped(upsert("own", 1, "mac", None, "x"), Scope::only("mac"));
    assert_eq!(on_phone.apply(&mac, own.clone()), Ok(Applied::Staged));
    assert!(on_phone.tree("own").is_none());
    assert_eq!(on_phone.proposals()[0].reason, ProposalReason::FromDesktop);
    assert_eq!(on_phone.accept_proposal(0), Some(Ok(Applied::Applied)));
    assert!(on_phone.tree("own").is_some());
    // The same update on the desktop itself applies directly.
    assert_eq!(on_mac.apply(&mac, own), Ok(Applied::Applied));
}

#[test]
fn a_new_entry_reusing_a_name_waits_for_a_tap() {
    let phone = member("phone", Role::Phone);
    let other = member("other-phone", Role::Phone);
    let mut replica = Replica::new(phone.clone());
    replica
        .apply(&phone, upsert("e1", 1, "phone", None, "x"))
        .unwrap();
    assert_eq!(
        replica.apply(&other, upsert("e2", 1, "other-phone", None, "y")),
        Ok(Applied::Staged)
    );
    assert_eq!(replica.proposals()[0].reason, ProposalReason::NameConflict);
    assert!(replica.reject_proposal(0).is_some());
    assert!(replica.proposals().is_empty());
}

#[test]
fn scope_filtering_and_revocation() {
    let phone = member("phone", Role::Phone);
    let vm = member("vm", Role::Headless);
    let narrow = scoped(
        upsert("e", 2, "phone", Some(v(1, "phone")), "x"),
        Scope::only("mac"),
    );
    let wide = Scope {
        any_computer: true,
        ..Scope::default()
    };
    assert_eq!(route_update(&narrow, Some(&wide), &phone), Route::Send);
    assert_eq!(route_update(&narrow, Some(&wide), &vm), Route::Revoke);
    assert_eq!(route_update(&narrow, None, &vm), Route::Skip);
    assert_eq!(
        route_update(&narrow, None, &member("mac", Role::Desktop)),
        Route::Send
    );
    let local = EntryUpdate {
        body: match narrow.body.clone() {
            UpdateBody::Upsert {
                name,
                label,
                note,
                scope,
                default_destination,
                origin,
                value,
                ..
            } => UpdateBody::Upsert {
                name,
                label,
                note,
                scope,
                default_destination,
                origin,
                sync: SyncMode::LocalOnly,
                value,
            },
            other => other,
        },
        ..narrow.clone()
    };
    assert_eq!(route_update(&local, None, &phone), Route::Skip);

    // A computer refuses an entry outside its scope, and a revoked entry
    // cannot come back at an old version.
    let mut on_vm = Replica::new(vm.clone());
    assert_eq!(on_vm.apply(&phone, narrow), Err(Rejection::NotEntitled));
    on_vm
        .apply(&phone, upsert("e", 1, "phone", None, "x"))
        .unwrap();
    on_vm
        .revoke(
            &phone,
            Revocation {
                entry_id: "e".to_owned(),
                version: v(2, "phone"),
                at: 0,
            },
        )
        .unwrap();
    assert!(on_vm.tree("e").is_none());
    assert_eq!(
        on_vm.apply(&phone, upsert("e", 1, "phone", None, "x")),
        Ok(Applied::Revoked)
    );
}

#[test]
fn tombstones_expire_after_a_year() {
    let phone = member("phone", Role::Phone);
    let mut replica = Replica::new(phone.clone());
    replica
        .apply(&phone, upsert("e", 1, "phone", None, "x"))
        .unwrap();
    let tomb = EntryUpdate {
        entry_id: "e".to_owned(),
        version: v(2, "phone"),
        parent: Some(v(1, "phone")),
        body: UpdateBody::Tombstone { at: 100 },
    };
    replica.apply(&phone, tomb).unwrap();
    replica.prune(100 + TOMBSTONE_TTL_SECS);
    assert!(replica.tree("e").is_some());
    replica.prune(101 + TOMBSTONE_TTL_SECS);
    assert!(replica.tree("e").is_none());
    assert_eq!(resync_needed(29 * 86_400), Resync::None);
    assert_eq!(resync_needed(31 * 86_400), Resync::Snapshot);
    assert_eq!(resync_needed(366 * 86_400), Resync::Discard);
}

#[test]
fn sequence_gaps_ask_for_resync() {
    let mut tracker = SequenceTracker::default();
    assert_eq!(tracker.observe("a", 1), SeqOutcome::InOrder);
    assert_eq!(tracker.observe("a", 1), SeqOutcome::Duplicate);
    assert_eq!(tracker.observe("a", 3), SeqOutcome::Gap { expected: 2 });
    tracker.reset("a", 3);
    assert_eq!(tracker.observe("a", 4), SeqOutcome::InOrder);
}

struct Signed;

impl ReceiptVerifier for Signed {
    fn verify(&self, computer: &str, payload: &[u8], receipt: &str) -> bool {
        receipt == format!("{computer}:{}", payload.len())
    }
}

fn record(computer: &str, generation: u64, state: DeliveryState) -> DeliveryRecord {
    let mut record = DeliveryRecord {
        entry_id: "e".to_owned(),
        computer: computer.to_owned(),
        target: DeliveryTarget::Computer,
        dest: "env".to_owned(),
        generation,
        state,
        at: 0,
        receipt: None,
    };
    record.receipt = Some(format!("{computer}:{}", record.signed_payload().len()));
    record
}

#[test]
fn delivery_records_merge_as_a_location_set() {
    let mut set = DeliverySet::default();
    assert_eq!(
        set.merge(record("mac", 1, DeliveryState::Written), &Signed),
        Ok(true)
    );
    assert_eq!(
        set.merge(record("vm", 1, DeliveryState::Written), &Signed),
        Ok(true)
    );
    assert_eq!(set.live("e").count(), 2);
    // A removal of generation 1 beats its write; an older one changes nothing.
    assert_eq!(
        set.merge(record("mac", 1, DeliveryState::Removed), &Signed),
        Ok(true)
    );
    assert_eq!(
        set.merge(record("mac", 1, DeliveryState::Written), &Signed),
        Ok(false)
    );
    assert_eq!(set.live("e").count(), 1);
    // A newer write wins over the removal; a stale removal does not undo it.
    assert_eq!(
        set.merge(record("mac", 2, DeliveryState::Written), &Signed),
        Ok(true)
    );
    assert_eq!(
        set.merge(record("mac", 1, DeliveryState::Removed), &Signed),
        Ok(false)
    );
    assert_eq!(set.live("e").count(), 2);
    // A record without a valid receipt is refused.
    let mut forged = record("other", 1, DeliveryState::Written);
    forged.receipt = Some("forged".to_owned());
    assert_eq!(set.merge(forged, &Signed), Err(Rejection::InvalidReceipt));
}

fn revocation(entry_id: &str, version: Version) -> Revocation {
    Revocation {
        entry_id: entry_id.to_owned(),
        version,
        at: 0,
    }
}

/// A desktop holding the phone's entry "e" at version 1, scoped to it.
fn desktop_holding_entry() -> (Replica, Member) {
    let phone = member("phone", Role::Phone);
    let mut desktop = Replica::new(member("desk", Role::Desktop));
    desktop
        .apply(&phone, upsert("e", 1, "phone", None, "x"))
        .unwrap();
    (desktop, phone)
}

#[test]
fn only_a_phone_may_revoke_in_its_own_name() {
    let (mut desktop, phone) = desktop_holding_entry();
    let other = member("other-desk", Role::Desktop);
    // Another desktop cannot delete or bury the entry, even at u64::MAX.
    for counter in [2, u64::MAX] {
        assert_eq!(
            desktop.revoke(&other, revocation("e", v(counter, "other-desk"))),
            Err(Rejection::DesktopScope)
        );
    }
    assert_eq!(
        desktop.revoke(&member("vm", Role::Headless), revocation("e", v(2, "vm"))),
        Err(Rejection::HeadlessWriter)
    );
    // A desktop cannot pass its revocation off as the phone's either.
    assert_eq!(
        desktop.revoke(&other, revocation("e", v(2, "phone"))),
        Err(Rejection::DesktopScope)
    );
    // A phone cannot sign a revocation in another member's name.
    assert_eq!(
        desktop.revoke(&phone, revocation("e", v(2, "other-phone"))),
        Err(Rejection::AuthorMismatch)
    );
    assert!(desktop.tree("e").is_some());
    // The entry still takes the phone's next version.
    assert_eq!(
        desktop.apply(&phone, upsert("e", 2, "phone", Some(v(1, "phone")), "y")),
        Ok(Applied::Applied)
    );
}

#[test]
fn a_revocation_must_follow_the_entry_it_revokes() {
    let (mut desktop, phone) = desktop_holding_entry();
    desktop
        .apply(&phone, upsert("e", 2, "phone", Some(v(1, "phone")), "y"))
        .unwrap();
    assert_eq!(
        desktop.revoke(&phone, revocation("e", v(0, "phone"))),
        Err(Rejection::CounterSkip)
    );
    // Older than what the entry holds now.
    assert_eq!(
        desktop.revoke(&phone, revocation("e", v(1, "phone"))),
        Err(Rejection::StaleRevocation)
    );
    // A jump past the next counter, which would hide the entry for good.
    for counter in [4, u64::MAX] {
        assert_eq!(
            desktop.revoke(&phone, revocation("e", v(counter, "phone"))),
            Err(Rejection::CounterSkip)
        );
    }
    assert!(desktop.tree("e").is_some());
    desktop
        .revoke(&phone, revocation("e", v(3, "phone")))
        .unwrap();
    assert!(desktop.tree("e").is_none());
    // The same revocation again, or an older one, is stale.
    assert_eq!(
        desktop.revoke(&phone, revocation("e", v(3, "phone"))),
        Err(Rejection::StaleRevocation)
    );
}

#[test]
fn a_phone_never_takes_a_revocation() {
    let phone = member("phone", Role::Phone);
    let mut on_phone = Replica::new(phone.clone());
    on_phone
        .apply(&phone, upsert("e", 1, "phone", None, "x"))
        .unwrap();
    let other = member("phone-2", Role::Phone);
    assert_eq!(
        on_phone.revoke(&other, revocation("e", v(2, "phone-2"))),
        Err(Rejection::NotEntitled)
    );
    assert!(on_phone.tree("e").is_some());
}

#[test]
fn out_of_order_desktop_tombstone_cannot_delete_shared_entry() {
    let phone = member("phone", Role::Phone);
    let rogue = member("desk-rogue", Role::Desktop);
    let victim = member("desk-victim", Role::Desktop);
    let mut on_victim = Replica::new(victim);

    // The rogue desktop sends a tombstone before the phone's shared parent arrives.
    let tombstone = EntryUpdate {
        entry_id: "shared".to_owned(),
        version: v(2, "desk-rogue"),
        parent: Some(v(1, "phone")),
        body: UpdateBody::Tombstone { at: 5 },
    };
    assert_eq!(
        on_victim.apply(&rogue, tombstone),
        Ok(Applied::Waiting),
        "missing parent queues the update until parent scope is known"
    );

    // When the phone's shared entry arrives, the waiting desktop tombstone must be dropped.
    let mut shared = upsert("shared", 1, "phone", None, "secret");
    if let UpdateBody::Upsert { scope, .. } = &mut shared.body {
        *scope = Scope {
            any_computer: true,
            ..Scope::default()
        };
    }
    assert_eq!(on_victim.apply(&phone, shared), Ok(Applied::Applied));
    let winner = on_victim.tree("shared").unwrap().winner().unwrap();
    assert_eq!(winner.version, v(1, "phone"));
    assert!(matches!(winner.body, UpdateBody::Upsert { .. }));

    // A parentless desktop tombstone must be rejected outright as well.
    let root_tombstone = EntryUpdate {
        entry_id: "shared".to_owned(),
        version: v(1, "desk-rogue"),
        parent: None,
        body: UpdateBody::Tombstone { at: 6 },
    };
    assert_eq!(
        on_victim.apply(&rogue, root_tombstone),
        Err(Rejection::DesktopScope)
    );
}

#[test]
fn out_of_order_desktop_tombstone_still_applies_to_its_own_entry() {
    let desk = member("desk", Role::Desktop);
    let mut replica = Replica::new(desk.clone());

    let tombstone = EntryUpdate {
        entry_id: "own".to_owned(),
        version: v(2, "desk"),
        parent: Some(v(1, "desk")),
        body: UpdateBody::Tombstone { at: 5 },
    };
    assert_eq!(replica.apply(&desk, tombstone), Ok(Applied::Waiting));

    let mut own = upsert("own", 1, "desk", None, "mine");
    if let UpdateBody::Upsert { scope, .. } = &mut own.body {
        *scope = Scope::only("desk");
    }
    assert_eq!(replica.apply(&desk, own), Ok(Applied::Applied));
    let winner = replica.tree("own").unwrap().winner().unwrap();
    assert_eq!(winner.version, v(2, "desk"));
    assert!(matches!(winner.body, UpdateBody::Tombstone { .. }));
}

#[test]
fn accepted_desktop_proposal_still_enforces_parent_scope_checks() {
    let phone = member("phone", Role::Phone);
    let rogue = member("desk-rogue", Role::Desktop);
    let victim = member("desk-victim", Role::Desktop);

    // Case 1: proposal is accepted BEFORE the referenced parent arrives.
    let mut on_phone = Replica::new(phone.clone());
    let rogue_tombstone = EntryUpdate {
        entry_id: "victim-entry".to_owned(),
        version: v(2, "desk-rogue"),
        parent: Some(v(1, "desk-victim")),
        body: UpdateBody::Tombstone { at: 5 },
    };
    assert_eq!(
        on_phone.apply(&rogue, rogue_tombstone.clone()),
        Ok(Applied::Staged)
    );
    assert_eq!(on_phone.accept_proposal(0), Some(Ok(Applied::Waiting)));

    let mut victim_root = upsert("victim-entry", 1, "desk-victim", None, "victim-secret");
    if let UpdateBody::Upsert { scope, .. } = &mut victim_root.body {
        *scope = Scope::only("desk-victim");
    }
    assert_eq!(
        on_phone.apply(&victim, victim_root.clone()),
        Ok(Applied::Staged)
    );
    assert_eq!(on_phone.accept_proposal(0), Some(Ok(Applied::Applied)));
    let winner = on_phone.tree("victim-entry").unwrap().winner().unwrap();
    assert_eq!(winner.version, v(1, "desk-victim"));
    assert!(matches!(winner.body, UpdateBody::Upsert { .. }));

    // Case 2: referenced parent arrives BEFORE the rogue proposal is accepted.
    let mut on_phone2 = Replica::new(phone);
    assert_eq!(
        on_phone2.apply(&rogue, rogue_tombstone),
        Ok(Applied::Staged)
    );
    assert_eq!(on_phone2.apply(&victim, victim_root), Ok(Applied::Staged));
    // Accept the victim's own root (index 1) first, then try accepting the rogue tombstone (index 0).
    assert_eq!(on_phone2.accept_proposal(1), Some(Ok(Applied::Applied)));
    assert_eq!(
        on_phone2.accept_proposal(0),
        Some(Err(Rejection::DesktopScope))
    );
    let winner2 = on_phone2.tree("victim-entry").unwrap().winner().unwrap();
    assert_eq!(winner2.version, v(1, "desk-victim"));
}
