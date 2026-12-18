#![allow(clippy::unwrap_used)]
use super::*;

#[test]
fn the_lending_computer_hears_which_pane_asked() {
    let pane = Caller {
        pane_id: Some("w1-2".to_owned()),
        ..Caller::default()
    };
    assert_eq!(owner(&pane), "pane w1-2");
    let terminal = Caller {
        pane_id: Some("w1-2".to_owned()),
        terminal_id: Some("t7".to_owned()),
        ..Caller::default()
    };
    assert_eq!(owner(&terminal), "terminal t7");
    assert_eq!(owner(&Caller::default()), "command line");
}

#[test]
fn answers_say_which_computer_they_come_from() {
    let done = on_host("mini-2", Response::done("Starting default"));
    assert_eq!(done, Response::done("On mini-2: Starting default"));
    let refused = on_host(
        "mini-2",
        Response::error(ErrorCode::Busy, "default is busy"),
    );
    assert_eq!(
        refused,
        Response::error(ErrorCode::Busy, "On mini-2: default is busy")
    );
}

fn png(width: u32, height: u32) -> String {
    let screen = image::RgbImage::new(width, height);
    let mut bytes = std::io::Cursor::new(Vec::new());
    screen
        .write_to(&mut bytes, image::ImageFormat::Png)
        .unwrap();
    base64::engine::general_purpose::STANDARD.encode(bytes.into_inner())
}

#[test]
fn a_picture_is_written_only_when_it_is_the_png_it_says() {
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("shot.png");
    assert!(write_picture(&png(4, 3), 4, 3, &path).is_ok());
    assert!(path.is_file());
    let other = folder.path().join("other.png");
    assert!(matches!(
        write_picture(&png(4, 3), 8, 3, &other),
        Err(remote::Error::NotPng)
    ));
    let text = base64::engine::general_purpose::STANDARD.encode(b"not a png");
    assert!(matches!(
        write_picture(&text, 4, 3, &other),
        Err(remote::Error::NotPng)
    ));
    assert!(matches!(
        write_picture("%%%", 4, 3, &other),
        Err(remote::Error::Base64(_))
    ));
    assert!(!other.exists());
}

#[test]
fn every_forwarded_request_names_its_machine() {
    let name = || "default".to_owned();
    for op in [
        TabOp::Machine { name: name() },
        TabOp::MachineClaim { name: name() },
        TabOp::MachineStart { name: name() },
        TabOp::MachineScreenshot {
            name: name(),
            path: "/tmp/x.png".to_owned(),
        },
        TabOp::MachineScroll {
            name: name(),
            x: 10,
            y: 20,
            delta_x: 0,
            delta_y: 3,
        },
        TabOp::MachineDrag {
            name: name(),
            from_x: 1,
            from_y: 2,
            to_x: 3,
            to_y: 4,
            button: crate::control::protocol::tabs::MachineButton::Left,
        },
        TabOp::MachineMove {
            name: name(),
            x: 5,
            y: 6,
        },
        TabOp::MachineWait {
            name: name(),
            wait_seconds: 10,
        },
    ] {
        assert!(op.forwardable());
        assert_eq!(machine_name(&op), "default");
    }
}

#[test]
fn mcp_remote_owner_is_isolated_stable_across_disconnect_and_hides_session_secret() {
    let secret = "0123456789abcdef0123456789abcdef";
    let with_client = Caller {
        pane_id: Some("w1-2".to_owned()),
        via: Some(Via::Mcp {
            client: Some("Cursor".to_owned()),
            session: Some(secret.to_owned()),
        }),
        ..Caller::default()
    };
    let on_disconnect = Caller {
        via: Some(Via::Mcp {
            client: None,
            session: Some(secret.to_owned()),
        }),
        ..Caller::default()
    };
    let other_session = Caller {
        via: Some(Via::Mcp {
            client: Some("Cursor".to_owned()),
            session: Some("fedcba9876543210fedcba9876543210".to_owned()),
        }),
        ..Caller::default()
    };
    let owner_a = owner(&with_client);
    assert_eq!(owner_a, owner(&on_disconnect));
    assert_ne!(owner_a, owner(&other_session));
    assert!(
        !owner_a.contains(secret),
        "session secret must not leak: {owner_a}"
    );
    assert!(
        Via::Lend {
            borrower: "macbook".to_owned(),
            owner: owner_a,
        }
        .is_valid()
    );
}

#[gpui::test]
fn mcp_remote_driving_requires_a_remote_claim(cx: &mut gpui::TestAppContext) {
    let mcp_a = Caller {
        via: Some(Via::Mcp {
            client: Some("Cursor".to_owned()),
            session: Some("s1".to_owned()),
        }),
        ..Caller::default()
    };
    let mcp_b = Caller {
        via: Some(Via::Mcp {
            client: Some("Cursor".to_owned()),
            session: Some("s2".to_owned()),
        }),
        ..Caller::default()
    };
    cx.update(|cx| {
        // Local CLI caller needs no MCP remote claim.
        assert!(
            machine_claims::require_remote(&Caller::default(), "studio", "Studio", "dev", cx)
                .is_none()
        );
        // MCP caller without claim is refused before SSH.
        assert!(matches!(
            machine_claims::require_remote(&mcp_a, "studio", "Studio", "dev", cx),
            Some(Response::Error {
                code: ErrorCode::InvalidRequest,
                ..
            })
        ));
        machine_claims::record_remote(&mcp_a, "studio", "Studio", "dev", Instant::now(), cx);
        assert!(machine_claims::require_remote(&mcp_a, "studio", "Studio", "dev", cx).is_none());
        // Another MCP session is refused with Busy.
        assert!(matches!(
            machine_claims::require_remote(&mcp_b, "studio", "Studio", "dev", cx),
            Some(Response::Error {
                code: ErrorCode::Busy,
                ..
            })
        ));
        // After release, driving is refused again.
        machine_claims::release_remote(&mcp_a, "studio", "Studio", cx);
        assert!(machine_claims::require_remote(&mcp_a, "studio", "Studio", "dev", cx).is_none());
        machine_claims::release_remote(&mcp_a, "studio", "dev", cx);
        assert!(matches!(
            machine_claims::require_remote(&mcp_a, "studio", "Studio", "dev", cx),
            Some(Response::Error {
                code: ErrorCode::InvalidRequest,
                ..
            })
        ));
    });
}
