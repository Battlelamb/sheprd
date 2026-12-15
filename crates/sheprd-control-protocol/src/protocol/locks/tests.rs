#![allow(clippy::unwrap_used)]
use super::*;
use crate::protocol::{Call, Caller, ErrorCode, MAX_WAIT_SECONDS, Request, Response};

#[test]
fn lock_requests_have_a_stable_wire_form() {
    let claim = Request::Lock(Call {
        caller: Caller {
            pane_id: Some("w_1:p1".into()),
            ..Caller::default()
        },
        op: LockOp::Claim {
            paths: vec!["/repo/src/lib.rs".into()],
            wait_seconds: 30,
            reason: Some("refactor".into()),
            provenance: LockProvenance::Hook,
        },
    });
    let encoded = serde_json::to_string(&claim).unwrap();
    assert_eq!(serde_json::from_str::<Request>(&encoded).unwrap(), claim);
    assert_eq!(claim.wait_seconds(), 30);

    let release = Request::Lock(Call {
        caller: Caller::default(),
        op: LockOp::Release {
            paths: Vec::new(),
            all: true,
            hook_only: true,
        },
    });
    let encoded = serde_json::to_string(&release).unwrap();
    assert_eq!(serde_json::from_str::<Request>(&encoded).unwrap(), release);

    let list = Request::Lock(Call {
        caller: Caller::default(),
        op: LockOp::List {
            all: false,
            root: Some("/repo".into()),
            include_recent: true,
        },
    });
    let encoded = serde_json::to_string(&list).unwrap();
    assert_eq!(serde_json::from_str::<Request>(&encoded).unwrap(), list);

    let check = Request::Lock(Call {
        caller: Caller::default(),
        op: LockOp::Check {
            paths: vec!["/repo/src/a.rs".into()],
        },
    });
    let encoded = serde_json::to_string(&check).unwrap();
    assert_eq!(serde_json::from_str::<Request>(&encoded).unwrap(), check);

    let unlock = Request::Lock(Call {
        caller: Caller::default(),
        op: LockOp::Unlock {
            paths: vec!["/repo/src/a.rs".into()],
            force: true,
        },
    });
    let encoded = serde_json::to_string(&unlock).unwrap();
    assert_eq!(serde_json::from_str::<Request>(&encoded).unwrap(), unlock);
}

#[test]
fn lock_replies_and_deadlock_error_round_trip() {
    let owner = LockOwnerInfo {
        pane_id: Some("w_1:p1".into()),
        terminal_id: None,
        label: Some("Claude".into()),
        agent_status: Some("working".into()),
        blocked: false,
    };
    let entry = LockEntry {
        endpoint: "local".into(),
        path: "/repo/src/a.rs".into(),
        owner: owner.clone(),
        provenance: LockProvenance::Manual,
        reason: Some("editing".into()),
        remaining_seconds: 890,
    };
    let recent_entry = RecentLockEntry {
        endpoint: "local".into(),
        path: "/repo/src/c.rs".into(),
        owner: owner.clone(),
        provenance: LockProvenance::Hook,
        reason: Some("hook:Edit".into()),
        outcome: LockReleaseKind::TurnEnded,
        released_seconds_ago: 12,
    };
    for reply in [
        Reply::Claimed {
            locks: vec![entry.clone()],
            waited: true,
        },
        Reply::Released {
            paths: vec!["/repo/src/a.rs".into()],
        },
        Reply::Listed {
            locks: vec![entry],
            waiters: vec![LockWaiterInfo {
                endpoint: "local".into(),
                owner: owner.clone(),
                paths: vec!["/repo/src/b.rs".into()],
                waiting_seconds: 4,
                blocked_by: vec![owner.clone()],
            }],
            recent: vec![recent_entry.clone()],
        },
        Reply::Checked {
            available: false,
            conflicts: vec![LockConflict {
                requested_path: "/repo/src/a.rs".into(),
                held_path: "/repo/src".into(),
                holder: owner,
                provenance: LockProvenance::Hook,
                reason: None,
                remaining_seconds: 600,
            }],
            recent: vec![recent_entry],
        },
        Reply::Unlocked {
            paths: vec!["/repo/src/a.rs".into()],
            pending_confirmation: true,
            message: "Confirm in Sheprd".into(),
        },
    ] {
        let response = Response::Lock { reply };
        let encoded = serde_json::to_string(&response).unwrap();
        assert_eq!(
            serde_json::from_str::<Response>(&encoded).unwrap(),
            response
        );
    }

    let deadlock = Response::error(ErrorCode::Deadlock, "Deadlock cycle detected");
    let encoded = serde_json::to_string(&deadlock).unwrap();
    assert_eq!(
        encoded,
        r#"{"status":"error","code":"deadlock","message":"Deadlock cycle detected"}"#
    );
    assert_eq!(
        serde_json::from_str::<Response>(&encoded).unwrap(),
        deadlock
    );
}

#[test]
fn lock_validation_rejects_malformed_and_oversized_inputs() {
    assert!(
        LockOp::Claim {
            paths: vec![],
            wait_seconds: 0,
            reason: None,
            provenance: LockProvenance::Manual,
        }
        .validate()
        .is_err()
    );
    assert!(
        LockOp::Claim {
            paths: (0..=MAX_PATHS).map(|i| format!("/repo/{i}")).collect(),
            wait_seconds: 0,
            reason: None,
            provenance: LockProvenance::Manual,
        }
        .validate()
        .is_err()
    );
    assert!(
        LockOp::Claim {
            paths: vec!["/repo/a.rs".into()],
            wait_seconds: MAX_WAIT_SECONDS + 1,
            reason: None,
            provenance: LockProvenance::Manual,
        }
        .validate()
        .is_err()
    );
    assert!(
        LockOp::Claim {
            paths: vec!["/repo/a.rs".into()],
            wait_seconds: 0,
            reason: Some("x".repeat(MAX_REASON + 1)),
            provenance: LockProvenance::Manual,
        }
        .validate()
        .is_err()
    );
    assert!(
        LockOp::Claim {
            paths: vec!["/repo/a\nb.rs".into()],
            wait_seconds: 0,
            reason: None,
            provenance: LockProvenance::Manual,
        }
        .validate()
        .is_err()
    );
    assert!(
        LockOp::Release {
            paths: vec![],
            all: false,
            hook_only: false,
        }
        .validate()
        .is_err()
    );
    assert!(
        LockOp::Unlock {
            paths: vec!["/repo/a.rs".into()],
            force: false,
        }
        .validate()
        .is_err()
    );
    assert!(
        serde_json::from_str::<Request>(
            r#"{"method":"lock","caller":{},"op":{"op":"claim","paths":["/a"],"extra":1}}"#
        )
        .is_err()
    );
}
