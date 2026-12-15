#![allow(clippy::unwrap_used)]

use super::{
    engine::{ClaimOutcome, ClaimRequest, LockTable, OwnerKey, OwnerMeta, ReleaseError},
    path::{NormalizedPath, canonicalize_for_lock},
};
use crate::control::protocol::locks::LockProvenance;
use std::{
    path::Path,
    time::{Duration, Instant},
};

fn owner(pane: &str) -> OwnerKey {
    OwnerKey {
        daemon: Some("/tmp/herdr.sock".into()),
        pane: Some(pane.into()),
        terminal: None,
    }
}

fn meta(label: &str, status: &str) -> OwnerMeta {
    OwnerMeta {
        label: Some(label.into()),
        agent_status: Some(status.into()),
        blocked: status == "blocked",
    }
}

fn path(p: &str) -> NormalizedPath {
    NormalizedPath::from_resolved(Path::new(p))
}

fn claim_req(
    pane: &str,
    paths: &[&str],
    provenance: LockProvenance,
    seq: Option<u64>,
) -> ClaimRequest {
    ClaimRequest {
        endpoint: "local".into(),
        owner: owner(pane),
        owner_meta: meta(pane, "working"),
        paths: paths.iter().map(|p| path(p)).collect(),
        provenance,
        reason: None,
        ttl: Duration::from_secs(60),
        waiter_sequence: seq,
    }
}

#[test]
fn component_prefix_does_not_confuse_sibling_names() {
    let foo = path("/repo/src/foo");
    let foobar = path("/repo/src/foobar");
    let child = path("/repo/src/foo/bar.rs");
    let root = path("/repo");

    assert!(!foo.conflicts_with(&foobar));
    assert!(foo.conflicts_with(&child));
    assert!(child.conflicts_with(&foo));
    assert!(root.conflicts_with(&foo));
    assert!(root.conflicts_with(&foobar));
}

#[test]
fn canonicalize_handles_symlinks_and_nonexistent_children() {
    let dir = tempfile::tempdir().unwrap();
    let real = dir.path().join("real");
    std::fs::create_dir_all(&real).unwrap();

    #[cfg(unix)]
    {
        let link = dir.path().join("link");
        std::os::unix::fs::symlink(&real, &link).unwrap();
        let a = canonicalize_for_lock(&real.join("sub/new_file.rs")).unwrap();
        let b = canonicalize_for_lock(&link.join("sub/other/../new_file.rs")).unwrap();
        assert_eq!(a, b);
        assert!(a.conflicts_with(&b));
    }

    let missing = canonicalize_for_lock(&real.join("nested/brand_new.rs")).unwrap();
    let parent = canonicalize_for_lock(&real.join("nested")).unwrap();
    assert!(parent.conflicts_with(&missing));
}

#[test]
fn atomic_multi_path_claim_grants_all_or_nothing() {
    let mut table = LockTable::default();
    let now = Instant::now();

    assert!(matches!(
        table.try_claim(
            claim_req("p1", &["/repo/b.rs"], LockProvenance::Manual, None),
            now
        ),
        ClaimOutcome::Granted(_)
    ));

    // p2 requests a.rs and b.rs together: must fail atomically and NOT hold a.rs.
    assert!(matches!(
        table.try_claim(
            claim_req(
                "p2",
                &["/repo/a.rs", "/repo/b.rs"],
                LockProvenance::Manual,
                None
            ),
            now
        ),
        ClaimOutcome::Conflict { .. }
    ));

    // p3 can still claim a.rs immediately because p2 acquired nothing.
    assert!(matches!(
        table.try_claim(
            claim_req("p3", &["/repo/a.rs"], LockProvenance::Manual, None),
            now
        ),
        ClaimOutcome::Granted(_)
    ));
}

#[test]
fn ab_ba_deadlock_detected_immediately() {
    let mut table = LockTable::default();
    let now = Instant::now();

    assert!(matches!(
        table.try_claim(
            claim_req("A", &["/repo/a.rs"], LockProvenance::Hook, None),
            now
        ),
        ClaimOutcome::Granted(_)
    ));
    assert!(matches!(
        table.try_claim(
            claim_req("B", &["/repo/b.rs"], LockProvenance::Hook, None),
            now
        ),
        ClaimOutcome::Granted(_)
    ));

    // A waits on b.rs (held by B) -> allowed.
    let (_guard_a, _seq_a) = table
        .register_waiter(
            "local",
            owner("A"),
            meta("A", "working"),
            vec![path("/repo/b.rs")],
            now,
        )
        .unwrap();

    // B tries to wait on a.rs (held by A) -> instant Deadlock!
    let err = table
        .register_waiter(
            "local",
            owner("B"),
            meta("B", "working"),
            vec![path("/repo/a.rs")],
            now,
        )
        .err()
        .unwrap_or_else(|| panic!("AB-BA cycle must be rejected"));
    let msg = err.format_message();
    assert!(msg.contains("Deadlock detected"), "{msg}");
    assert!(msg.contains(path("/repo/b.rs").as_str()), "{msg}");
    assert!(msg.contains(path("/repo/a.rs").as_str()), "{msg}");
}

#[test]
fn three_way_deadlock_cycle_detected() {
    let mut table = LockTable::default();
    let now = Instant::now();

    for (p, f) in [
        ("A", "/repo/a.rs"),
        ("B", "/repo/b.rs"),
        ("C", "/repo/c.rs"),
    ] {
        assert!(matches!(
            table.try_claim(claim_req(p, &[f], LockProvenance::Manual, None), now),
            ClaimOutcome::Granted(_)
        ));
    }

    let (_ga, _) = table
        .register_waiter(
            "local",
            owner("A"),
            meta("A", "working"),
            vec![path("/repo/b.rs")],
            now,
        )
        .unwrap();
    let (_gb, _) = table
        .register_waiter(
            "local",
            owner("B"),
            meta("B", "working"),
            vec![path("/repo/c.rs")],
            now,
        )
        .unwrap();

    // C waiting on a.rs closes C -> A -> B -> C.
    let err = table
        .register_waiter(
            "local",
            owner("C"),
            meta("C", "working"),
            vec![path("/repo/a.rs")],
            now,
        )
        .err()
        .unwrap_or_else(|| panic!("3-way cycle must be rejected"));
    let msg = err.format_message();
    assert!(msg.contains("A"), "{msg}");
    assert!(msg.contains("B"), "{msg}");
    assert!(msg.contains("C"), "{msg}");
}

#[test]
fn directory_upgrade_deadlock_detected() {
    let mut table = LockTable::default();
    let now = Instant::now();

    assert!(matches!(
        table.try_claim(
            claim_req("A", &["/repo/src/a.rs"], LockProvenance::Hook, None),
            now
        ),
        ClaimOutcome::Granted(_)
    ));
    assert!(matches!(
        table.try_claim(
            claim_req("B", &["/repo/src/b.rs"], LockProvenance::Hook, None),
            now
        ),
        ClaimOutcome::Granted(_)
    ));

    // A wants checkout root `.` -> blocked by B.
    let (_ga, _) = table
        .register_waiter(
            "local",
            owner("A"),
            meta("A", "working"),
            vec![path("/repo")],
            now,
        )
        .unwrap();

    // B also wants `.` -> cycle with A!
    assert!(
        table
            .register_waiter(
                "local",
                owner("B"),
                meta("B", "working"),
                vec![path("/repo")],
                now
            )
            .is_err()
    );
}

#[test]
fn fifo_barrier_prevents_starvation_without_blocking_active_holders() {
    let mut table = LockTable::default();
    let now = Instant::now();

    // A holds src/a.rs.
    assert!(matches!(
        table.try_claim(
            claim_req("A", &["/repo/src/a.rs"], LockProvenance::Hook, None),
            now
        ),
        ClaimOutcome::Granted(_)
    ));

    // B queues for checkout root `/repo`.
    let (_gb, seq_b) = table
        .register_waiter(
            "local",
            owner("B"),
            meta("B", "working"),
            vec![path("/repo")],
            now,
        )
        .unwrap();

    // Brand-new C (holding nothing B waits on) trying to claim disjoint src/c.rs
    // must queue behind B so B never starves.
    match table.try_claim(
        claim_req("C", &["/repo/src/c.rs"], LockProvenance::Hook, None),
        now,
    ) {
        ClaimOutcome::Conflict { queued_behind, .. } => {
            assert_eq!(queued_behind.len(), 1);
            assert_eq!(queued_behind[0].pane_id.as_deref(), Some("B"));
        }
        other => panic!("expected C to queue behind B, got {other:?}"),
    }

    // Existing holder A (which B IS waiting on) claiming disjoint src/d.rs
    // MUST succeed immediately rather than deadlocking against B's barrier!
    assert!(matches!(
        table.try_claim(
            claim_req("A", &["/repo/src/d.rs"], LockProvenance::Hook, None),
            now
        ),
        ClaimOutcome::Granted(_)
    ));

    // Once A releases all locks, B's claim succeeds immediately.
    table
        .release(Some("local"), &owner("A"), &[], true, false, now)
        .unwrap();
    assert!(matches!(
        table.try_claim(
            claim_req("B", &["/repo"], LockProvenance::Hook, Some(seq_b)),
            now
        ),
        ClaimOutcome::Granted(_)
    ));
}

#[test]
fn waiter_guard_drop_removes_wfg_edge_immediately() {
    let mut table = LockTable::default();
    let now = Instant::now();

    assert!(matches!(
        table.try_claim(
            claim_req("A", &["/repo/a.rs"], LockProvenance::Hook, None),
            now
        ),
        ClaimOutcome::Granted(_)
    ));
    assert!(matches!(
        table.try_claim(
            claim_req("B", &["/repo/b.rs"], LockProvenance::Hook, None),
            now
        ),
        ClaimOutcome::Granted(_)
    ));

    let (guard_a, _) = table
        .register_waiter(
            "local",
            owner("A"),
            meta("A", "working"),
            vec![path("/repo/b.rs")],
            now,
        )
        .unwrap();
    drop(guard_a);

    // After A's Watch dropped (disconnect/timeout), B can safely wait on a.rs.
    let (_guard_b, _) = table
        .register_waiter(
            "local",
            owner("B"),
            meta("B", "working"),
            vec![path("/repo/a.rs")],
            now,
        )
        .unwrap();
}

#[test]
fn provenance_turn_release_keeps_manual_locks_and_releases_hook_locks() {
    let mut table = LockTable::default();
    let now = Instant::now();

    assert!(matches!(
        table.try_claim(
            claim_req("A", &["/repo/hook.rs"], LockProvenance::Hook, None),
            now
        ),
        ClaimOutcome::Granted(_)
    ));
    assert!(matches!(
        table.try_claim(
            claim_req("A", &["/repo/manual.rs"], LockProvenance::Manual, None),
            now
        ),
        ClaimOutcome::Granted(_)
    ));

    // Re-claiming a manual lock from a hook must NOT downgrade it to Hook.
    assert!(matches!(
        table.try_claim(
            claim_req("A", &["/repo/manual.rs"], LockProvenance::Hook, None),
            now
        ),
        ClaimOutcome::Granted(_)
    ));

    // Syncing Working -> Idle auto-releases only hook.rs.
    table.sync_owner_states(|_| Some(meta("A", "working")), now);
    table.sync_owner_states(|_| Some(meta("A", "idle")), now);

    let (locks, _) = table.list("local", None, true, now);
    assert_eq!(locks.len(), 1);
    assert_eq!(locks[0].path, path("/repo/manual.rs").as_str());
    assert_eq!(locks[0].provenance, LockProvenance::Manual);
}

#[test]
fn ttl_expiry_and_pane_close_prune_locks_and_report_blocked_holders() {
    let mut table = LockTable::default();
    let t0 = Instant::now();

    assert!(matches!(
        table.try_claim(
            claim_req("A", &["/repo/a.rs"], LockProvenance::Manual, None),
            t0
        ),
        ClaimOutcome::Granted(_)
    ));
    table.sync_owner_states(|_| Some(meta("A", "blocked")), t0);

    match table.try_claim(
        claim_req("B", &["/repo/a.rs"], LockProvenance::Hook, None),
        t0,
    ) {
        ClaimOutcome::Conflict {
            any_holder_blocked, ..
        } => assert!(any_holder_blocked),
        other => panic!("expected conflict, got {other:?}"),
    }

    // Another owner cannot release A's lock.
    assert!(matches!(
        table.release(
            Some("local"),
            &owner("B"),
            &[path("/repo/a.rs")],
            false,
            false,
            t0
        ),
        Err(ReleaseError::OwnedByOther(_))
    ));

    // Pane close prunes immediately.
    assert_eq!(
        table.prune_dead_owners(|o| o.pane.as_deref() != Some("A"), t0),
        1
    );
    assert!(table.list("local", None, true, t0).0.is_empty());

    // TTL expiry prunes after deadline.
    assert!(matches!(
        table.try_claim(
            claim_req("B", &["/repo/b.rs"], LockProvenance::Manual, None),
            t0
        ),
        ClaimOutcome::Granted(_)
    ));
    assert_eq!(table.prune_expired(t0 + Duration::from_secs(61)), 1);
    assert!(
        table
            .list("local", None, true, t0 + Duration::from_secs(61))
            .0
            .is_empty()
    );
}

#[gpui::test]
fn local_sessions_with_different_daemons_share_lock_scope(cx: &mut gpui::TestAppContext) {
    let caller_a = crate::control::protocol::Caller {
        pane_id: Some("w_1:p1".into()),
        daemon_socket: Some("/tmp/herdr-session-a.sock".into()),
        ..Default::default()
    };
    let caller_b = crate::control::protocol::Caller {
        pane_id: Some("w_1:p1".into()),
        daemon_socket: Some("/tmp/herdr-session-b.sock".into()),
        ..Default::default()
    };
    let caller_core = crate::control::protocol::Caller {
        terminal_id: Some("t7".into()),
        ..Default::default()
    };

    let (ep_a, ep_b, ep_core) = cx.update(|cx| {
        (
            super::endpoint_for(&caller_a, cx),
            super::endpoint_for(&caller_b, cx),
            super::endpoint_for(&caller_core, cx),
        )
    });
    assert_eq!(ep_a, "local");
    assert_eq!(ep_b, "local");
    assert_eq!(ep_core, "local");

    let mut table = LockTable::default();
    let now = Instant::now();
    let owner_a = OwnerKey::from_caller(&caller_a).unwrap();
    let owner_b = OwnerKey::from_caller(&caller_b).unwrap();
    let owner_core = OwnerKey::from_caller(&caller_core).unwrap();
    assert_ne!(owner_a, owner_b);

    assert!(matches!(
        table.try_claim(
            ClaimRequest {
                endpoint: ep_a,
                owner: owner_a.clone(),
                owner_meta: meta("Session A", "working"),
                paths: vec![path("/repo/shared.rs")],
                provenance: LockProvenance::Hook,
                reason: None,
                ttl: Duration::from_secs(60),
                waiter_sequence: None,
            },
            now,
        ),
        ClaimOutcome::Granted(_)
    ));

    // Second local Herdr session and local herdr-core terminal must both conflict.
    for (ep, owner_key) in [(ep_b.clone(), owner_b.clone()), (ep_core, owner_core)] {
        assert!(matches!(
            table.try_claim(
                ClaimRequest {
                    endpoint: ep,
                    owner: owner_key,
                    owner_meta: meta("Other", "working"),
                    paths: vec![path("/repo/shared.rs")],
                    provenance: LockProvenance::Hook,
                    reason: None,
                    ttl: Duration::from_secs(60),
                    waiter_sequence: None,
                },
                now,
            ),
            ClaimOutcome::Conflict { .. }
        ));
    }

    // Unlock ownership checks must compare the full OwnerKey including daemon,
    // so Session B's matching `w_1:p1` still requires confirmation.
    let shared = [path("/repo/shared.rs")];
    let (matches_a, owns_a) = table.matching_for_unlock("local", Some(&owner_a), &shared, now);
    assert_eq!(matches_a.len(), 1);
    assert!(owns_a, "owning session must be recognized as full owner");

    let (matches_b, owns_b) = table.matching_for_unlock("local", Some(&owner_b), &shared, now);
    assert_eq!(matches_b.len(), 1);
    assert!(
        !owns_b,
        "other local daemon with same pane_id must not bypass unlock confirmation"
    );
    let _ = ep_b;
}

#[test]
fn parallel_claims_and_waits_preserve_wfg_edges_and_detect_deadlocks() {
    let mut table = LockTable::default();
    let now = Instant::now();

    for (p, f) in [
        ("A", "/repo/a.rs"),
        ("B", "/repo/b.rs"),
        ("C", "/repo/d.rs"),
    ] {
        assert!(matches!(
            table.try_claim(claim_req(p, &[f], LockProvenance::Hook, None), now),
            ClaimOutcome::Granted(_)
        ));
    }

    // A waits on B's b.rs.
    let (_wait_a_on_b, _) = table
        .register_waiter(
            "local",
            owner("A"),
            meta("A", "working"),
            vec![path("/repo/b.rs")],
            now,
        )
        .unwrap();

    // A makes a parallel claim for free file c.rs -> succeeds WITHOUT erasing A's wait on B.
    assert!(matches!(
        table.try_claim(
            claim_req("A", &["/repo/c.rs"], LockProvenance::Hook, None),
            now
        ),
        ClaimOutcome::Granted(_)
    ));

    // A also starts a second parallel wait on C's d.rs -> BOTH waits stay active.
    let (_wait_a_on_c, _) = table
        .register_waiter(
            "local",
            owner("A"),
            meta("A", "working"),
            vec![path("/repo/d.rs")],
            now,
        )
        .unwrap();

    // B waiting on a.rs closes B -> A -> B via A's first wait.
    let err_b = table
        .register_waiter(
            "local",
            owner("B"),
            meta("B", "working"),
            vec![path("/repo/a.rs")],
            now,
        )
        .err()
        .unwrap_or_else(|| panic!("B -> A -> B cycle must still be detected"));
    let msg_b = err_b.format_message();
    assert!(msg_b.contains(path("/repo/b.rs").as_str()), "{msg_b}");

    // C waiting on c.rs closes C -> A -> C via A's second wait.
    let err_c = table
        .register_waiter(
            "local",
            owner("C"),
            meta("C", "working"),
            vec![path("/repo/c.rs")],
            now,
        )
        .err()
        .unwrap_or_else(|| panic!("C -> A -> C cycle must still be detected"));
    let msg_c = err_c.format_message();
    assert!(msg_c.contains(path("/repo/d.rs").as_str()), "{msg_c}");
}

#[test]
fn broad_hook_claim_keeps_manual_child_lock_separate() {
    let mut table = LockTable::default();
    let now = Instant::now();

    // User manually locks src/a.rs.
    assert!(matches!(
        table.try_claim(
            claim_req("A", &["/repo/src/a.rs"], LockProvenance::Manual, None),
            now
        ),
        ClaimOutcome::Granted(_)
    ));

    // Hook claims broad checkout root /repo (e.g. git commit).
    assert!(matches!(
        table.try_claim(claim_req("A", &["/repo"], LockProvenance::Hook, None), now),
        ClaimOutcome::Granted(_)
    ));

    let (locks, _) = table.list("local", None, true, now);
    assert_eq!(locks.len(), 2);
    assert!(locks.iter().any(|l| {
        l.path == path("/repo/src/a.rs").as_str() && l.provenance == LockProvenance::Manual
    }));
    assert!(
        locks
            .iter()
            .any(|l| l.path == path("/repo").as_str() && l.provenance == LockProvenance::Hook)
    );

    // Releasing src/a.rs drops only the manual child lock, not the broad hook lock.
    let removed = table
        .release(
            Some("local"),
            &owner("A"),
            &[path("/repo/src/a.rs")],
            false,
            false,
            now,
        )
        .unwrap();
    assert_eq!(removed, vec![path("/repo/src/a.rs").as_str().to_owned()]);
    let (locks, _) = table.list("local", None, true, now);
    assert_eq!(locks.len(), 1);
    assert_eq!(locks[0].path, path("/repo").as_str());
    assert_eq!(locks[0].provenance, LockProvenance::Hook);

    // Re-add manual child lock and verify turn-end hook release keeps it while dropping /repo.
    assert!(matches!(
        table.try_claim(
            claim_req("A", &["/repo/src/a.rs"], LockProvenance::Manual, None),
            now
        ),
        ClaimOutcome::Granted(_)
    ));
    table
        .release(Some("local"), &owner("A"), &[], true, true, now)
        .unwrap();
    let (locks, _) = table.list("local", None, true, now);
    assert_eq!(locks.len(), 1);
    assert_eq!(locks[0].path, path("/repo/src/a.rs").as_str());
    assert_eq!(locks[0].provenance, LockProvenance::Manual);
}

#[test]
fn recent_lock_history_tracks_released_and_turn_ended_locks_for_siblings() {
    use crate::control::protocol::locks::LockReleaseKind;

    let mut table = LockTable::default();
    let t0 = Instant::now();

    assert!(matches!(
        table.try_claim(
            claim_req("A", &["/repo/src/auth.rs"], LockProvenance::Hook, None),
            t0
        ),
        ClaimOutcome::Granted(_)
    ));
    // Turn ends for agent A: hook lock is released and recorded in recent history.
    table
        .release(
            Some("local"),
            &owner("A"),
            &[],
            true,
            true,
            t0 + Duration::from_secs(10),
        )
        .unwrap();

    let t1 = t0 + Duration::from_secs(25);
    let (active, _) = table.list("local", Some(&path("/repo")), false, t1);
    assert!(active.is_empty());

    let recent = table.recent("local", Some(&path("/repo")), false, t1);
    assert_eq!(recent.len(), 1);
    assert_eq!(recent[0].path, path("/repo/src/auth.rs").as_str());
    assert_eq!(recent[0].owner.pane_id.as_deref(), Some("A"));
    assert_eq!(recent[0].outcome, LockReleaseKind::TurnEnded);
    assert_eq!(recent[0].released_seconds_ago, 15);

    // Sibling B checking that path sees A's recent release; A itself is excluded.
    let for_b = table.recent_for("local", Some(&owner("B")), &[path("/repo/src/auth.rs")], t1);
    assert_eq!(for_b.len(), 1);
    let for_a = table.recent_for("local", Some(&owner("A")), &[path("/repo/src/auth.rs")], t1);
    assert!(for_a.is_empty());

    // Unrelated checkout root does not match.
    let other_root = table.recent("local", Some(&path("/other")), false, t1);
    assert!(other_root.is_empty());

    // After 60 minutes the recent record expires.
    let expired = table.recent(
        "local",
        Some(&path("/repo")),
        false,
        t0 + Duration::from_secs(3700),
    );
    assert!(expired.is_empty());
}
