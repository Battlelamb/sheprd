#![allow(clippy::unwrap_used)]
use super::*;
use crate::protocol::{Call, Caller, MAX_MESSAGE, Request, Response};
use serde_json::json;

#[test]
fn secret_requests_round_trip_and_reject_unexpected_fields() {
    for item in [
        json!({"op":"list","worktree":true}),
        json!({"op":"vault"}),
        json!({"op":"open"}),
        json!({"op":"open","name":"TOKEN"}),
        json!({"op":"log","from":"phone","since":42}),
        json!({"op":"remove","name":"TOKEN","worktree":false}),
    ] {
        let op: SecretOp = serde_json::from_value(item.clone()).unwrap();
        assert!(op.is_valid());
        let request = Request::Secret(Call {
            caller: Caller::default(),
            op,
        });
        let wire = serde_json::to_value(&request).unwrap();
        assert_eq!(wire["method"], "secret");
        assert_eq!(wire["op"], item);
        assert_eq!(serde_json::from_value::<Request>(wire).unwrap(), request);
    }
    for bad in [
        json!({"op":"open","value":"no"}),
        json!({"op":"remove","name":"KEY","yes":true}),
        json!({"op":"log","since":-1}),
    ] {
        assert!(serde_json::from_value::<SecretOp>(bad).is_err());
    }
}

#[test]
fn operands_are_bounded_before_use() {
    for name in ["", "KEY=value", "bad\n", &"a".repeat(129)] {
        assert!(
            !SecretOp::Open {
                name: Some(name.into())
            }
            .is_valid()
        );
        assert!(
            !SecretOp::Remove {
                name: name.into(),
                worktree: true
            }
            .is_valid()
        );
    }
    for from in [" ", "a\rb", &"x".repeat(257)] {
        assert!(
            !SecretOp::Log {
                from: Some(from.into()),
                since: None
            }
            .is_valid()
        );
    }
}

#[test]
fn only_metadata_survives_serialization() {
    let held = Held {
        name: "KEY".into(),
        device: "phone".into(),
        target: Target::Computer,
        worktree: None,
        dest: "env".into(),
        generation: 7,
        written: 42,
    };
    for reply in [
        Reply::List {
            held: vec![held.clone()],
        },
        Reply::ConfirmationRequired { copies: vec![held] },
        Reply::Vault {
            entries: vec![VaultEntry {
                name: "KEY".into(),
                label: "Service".into(),
                scope: Scope::only("desktop"),
                sync: SyncMode::LocalOnly,
                origin: CredentialOrigin::User,
                updated: 42,
                delivery_count: 1,
            }],
            pending_count: 2,
        },
        Reply::Log {
            events: vec![Event {
                time: 42,
                action: "deliver".into(),
                name: "KEY".into(),
                device: "phone".into(),
                target: Target::Computer,
                dest: "env".into(),
                request: None,
                result: "written".into(),
            }],
        },
    ] {
        let response = Response::Secret { reply };
        let wire = serde_json::to_string(&response).unwrap();
        assert!(wire.len() < MAX_MESSAGE);
        assert!(wire.starts_with(r#"{"status":"secret","reply":{"kind":"#));
        assert!(!wire.contains("value") && !wire.contains("sealed"));
        assert_eq!(serde_json::from_str::<Response>(&wire).unwrap(), response);
    }
}
