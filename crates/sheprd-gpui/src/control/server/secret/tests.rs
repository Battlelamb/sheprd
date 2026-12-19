#![allow(clippy::unwrap_used)]
use super::*;
use serde_json::json;

#[test]
fn local_ledger_is_filtered_by_path_and_remove_only_reports_candidates() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    let list = SecretOp::List { worktree: true };
    assert_eq!(
        daemon(dir, list.clone(), Some("/here")).unwrap(),
        Reply::List { held: vec![] }
    );
    let entry = |name: &str, path: &str| {
        json!({
            "name": name, "device": "phone", "workspace": "ws1", "worktree": path,
            "dest":"env-file:.env", "generation":2, "written":9, "value":"private-marker"
        })
    };
    let data = json!({"generation": 4, "held": [
        entry("TOKEN","/here"), entry("TOKEN","/old"), entry("OTHER","/here"),
        {"name":"TOKEN","device":"phone","dest":"env","generation":4,"written":10}
    ]})
    .to_string();
    fs::write(dir.join("env"), "TOKEN=private-marker").unwrap();
    for file in ["ledger.json", "held.json"] {
        fs::write(dir.join(file), &data).unwrap();
        let all = daemon(dir, SecretOp::List { worktree: false }, None).unwrap();
        assert!(
            !serde_json::to_string(&all)
                .unwrap()
                .contains("private-marker")
        );
        let Reply::List { held } = all else { panic!() };
        assert_eq!(held.len(), 4);
        assert_eq!(held[3].target, Target::Computer);
        assert_eq!(
            daemon(dir, list.clone(), Some("/here")).unwrap(),
            Reply::List {
                held: vec![held[0].clone(), held[2].clone()],
            }
        );
        let remove = SecretOp::Remove {
            name: "TOKEN".into(),
            worktree: true,
        };
        assert!(daemon(dir, remove.clone(), None).is_err());
        assert!(matches!(
            daemon(dir, remove.clone(), Some("/absent")),
            Err(Response::Error {
                code: ErrorCode::NotFound,
                ..
            })
        ));
        assert_eq!(
            daemon(dir, remove, Some("/here")).unwrap(),
            Reply::ConfirmationRequired {
                copies: vec![held[0].clone()],
            }
        );
        assert_eq!(fs::read_to_string(dir.join(file)).unwrap(), data);
        assert_eq!(
            fs::read_to_string(dir.join("env")).unwrap(),
            "TOKEN=private-marker"
        );
    }
}

#[test]
fn log_resolves_names_and_filters_device_and_time_inclusively() {
    let devices = [("p1", "My phone"), ("p2", "other"), ("p3", "other")];
    let resolve = |name| phone_id(devices.into_iter(), name);
    assert!(resolve("other").is_err());
    assert_eq!(resolve("lost").unwrap(), "lost");
    assert_eq!(resolve("p2").unwrap(), "p2");
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    let op = SecretOp::Log {
        from: Some(resolve("My phone").unwrap()),
        since: Some(12),
    };
    assert_eq!(
        daemon(dir, op.clone(), None).unwrap(),
        Reply::Log { events: vec![] }
    );
    let mut text = String::new();
    for (device, time) in [("p1", 11), ("p1", 12), ("p2", 13)] {
        text.push_str(&json!({
            "name":"KEY", "action":"deliver", "device": device, "time":time,
            "result":"written", "target":{"kind":"computer"}, "dest":"env", "value":"private-marker"
        }).to_string());
        text.push('\n');
    }
    fs::write(dir.join("audit.jsonl"), text).unwrap();
    let reply = daemon(dir, op, None).unwrap();
    assert!(
        !serde_json::to_string(&reply)
            .unwrap()
            .contains("private-marker")
    );
    let Reply::Log { events } = reply else {
        panic!()
    };
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].time, 12);
    assert_eq!(events[0].device, "p1");
}

#[test]
fn malformed_or_large_inputs_fail_without_echoing_contents() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    for (file, op, limit) in [
        (
            "audit.jsonl",
            SecretOp::Log {
                from: None,
                since: None,
            },
            AUDIT_LIMIT,
        ),
        (
            "held.json",
            SecretOp::List { worktree: false },
            LEDGER_LIMIT,
        ),
    ] {
        let path = dir.join(file);
        fs::write(
            &path,
            r#"{"held":"private-marker","time":"private-marker"}"#,
        )
        .unwrap();
        let err = daemon(dir, op.clone(), None).unwrap_err();
        assert!(
            !serde_json::to_string(&err)
                .unwrap()
                .contains("private-marker")
        );
        fs::File::create(&path).unwrap().set_len(limit + 1).unwrap();
        assert_eq!(
            read_file(&path, limit).unwrap_err().kind(),
            io::ErrorKind::InvalidData
        );
        assert!(daemon(dir, op, None).is_err());
    }
}

#[gpui::test]
fn socket_revalidates_names_and_honors_the_requested_window(cx: &mut gpui::TestAppContext) {
    use crate::control::{
        protocol::{Caller, Request},
        server,
    };
    let address = socket::test_address();
    let listener = socket::Server::bind(&address.path).unwrap();
    let mut state = server::State::default();
    for (window, op, expected) in [
        (
            None,
            SecretOp::Remove {
                name: "KEY=private-marker".into(),
                worktree: false,
            },
            ErrorCode::InvalidRequest,
        ),
        (Some(123), SecretOp::Vault, ErrorCode::NotFound),
        (None, SecretOp::Open { name: None }, ErrorCode::NoWindow),
    ] {
        let path = address.path.clone();
        let request = Request::Secret(Call {
            caller: Caller {
                window,
                ..Caller::default()
            },
            op,
        });
        let result = std::thread::spawn(move || socket::call(&path, &request).unwrap());
        let incoming = listener.next().unwrap();
        cx.update(|cx| server::serve(incoming, &mut state, cx));
        let response = result.join().unwrap();
        assert!(
            !serde_json::to_string(&response)
                .unwrap()
                .contains("private-marker")
        );
        assert!(matches!(response, Response::Error { code, .. } if code == expected));
    }
}
