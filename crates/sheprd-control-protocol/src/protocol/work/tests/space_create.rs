use super::*;
use sheprd_backend::TerminalBackend;

fn round_trip(op: WorkOp) -> String {
    let request = Request::Work(Call {
        caller: Caller::default(),
        op,
    });
    let text = serde_json::to_string(&request).unwrap();
    assert_eq!(serde_json::from_str::<Request>(&text).unwrap(), request);
    text
}

#[test]
fn space_create_requests_have_a_stable_wire_form() {
    assert!(
        round_trip(WorkOp::SpaceCreate {
            host: None,
            cwd: None,
            label: None,
            backend: None,
            focus: false,
        })
        .ends_with(r#""op":{"op":"space_create"}}"#)
    );
    let text = round_trip(WorkOp::SpaceCreate {
        host: None,
        cwd: Some("/work/app".into()),
        label: Some("api".into()),
        backend: Some(TerminalBackend::Tmux),
        focus: true,
    });
    assert!(text.ends_with(
        r#""op":{"op":"space_create","cwd":"/work/app","label":"api","backend":"tmux","focus":true}}"#
    ));
    for backend in [
        TerminalBackend::Herdr,
        TerminalBackend::Core,
        TerminalBackend::Tmux,
        TerminalBackend::Sheprd,
    ] {
        round_trip(WorkOp::SpaceCreate {
            host: None,
            cwd: None,
            label: None,
            backend: Some(backend),
            focus: false,
        });
    }
    let sheprd_text = round_trip(WorkOp::SpaceCreate {
        host: None,
        cwd: Some("/work/app".into()),
        label: Some("daemon".into()),
        backend: Some(TerminalBackend::Sheprd),
        focus: false,
    });
    assert!(sheprd_text.ends_with(
        r#""op":{"op":"space_create","cwd":"/work/app","label":"daemon","backend":"sheprd"}}"#
    ));
}

#[test]
fn space_create_requests_reject_unknown_fields_and_backends() {
    for invalid in [
        r#"{"method":"work","caller":{},"op":{"op":"space_create","backend":"t3code"}}"#,
        r#"{"method":"work","caller":{},"op":{"op":"space_create","backend":"other"}}"#,
        r#"{"method":"work","caller":{},"op":{"op":"space_create","name":"api"}}"#,
    ] {
        assert!(
            serde_json::from_str::<Request>(invalid).is_err(),
            "{invalid}"
        );
    }
}

#[test]
fn space_create_replies_round_trip() {
    let response = Response::Work {
        reply: Reply::Space {
            space: Box::new(SpaceInfo {
                host: "local".into(),
                workspace: "core-1".into(),
                backend: TerminalBackend::Core,
                label: "api".into(),
                path: Some("/work/api".into()),
                pane: None,
            }),
        },
    };
    let text = serde_json::to_string(&response).unwrap();
    assert_eq!(serde_json::from_str::<Response>(&text).unwrap(), response);
    assert!(!text.contains("pane"), "{text}");

    let herdr = Response::Work {
        reply: Reply::Space {
            space: Box::new(SpaceInfo {
                host: "local".into(),
                workspace: "w9".into(),
                backend: TerminalBackend::Herdr,
                label: "api".into(),
                path: Some("/work/api".into()),
                pane: Some("w9:p1".into()),
            }),
        },
    };
    let text = serde_json::to_string(&herdr).unwrap();
    assert_eq!(serde_json::from_str::<Response>(&text).unwrap(), herdr);
}
