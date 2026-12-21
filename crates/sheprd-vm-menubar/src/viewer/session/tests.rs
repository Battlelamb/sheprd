#![allow(clippy::unwrap_used, clippy::expect_used)]

use super::*;

#[test]
fn coalesce_keeps_the_last_move_and_sums_scrolls_in_order() {
    let click = AgentRequest::Click {
        x: 5,
        y: 6,
        button: agent::MachineButton::Left,
        count: 1,
    };
    let batch = vec![
        AgentRequest::Move { x: 1, y: 1 },
        AgentRequest::Move { x: 5, y: 6 },
        click.clone(),
        AgentRequest::Scroll {
            x: 5,
            y: 6,
            delta_x: 0,
            delta_y: 2,
        },
        AgentRequest::Scroll {
            x: 5,
            y: 6,
            delta_x: 1,
            delta_y: 99,
        },
        AgentRequest::Move { x: 9, y: 9 },
    ];
    assert_eq!(
        coalesce(batch),
        vec![
            AgentRequest::Move { x: 5, y: 6 },
            click,
            AgentRequest::Scroll {
                x: 5,
                y: 6,
                delta_x: 1,
                delta_y: 100,
            },
            AgentRequest::Move { x: 9, y: 9 },
        ]
    );
}

#[test]
fn input_without_a_human_lease_is_dropped_with_a_hint() {
    let dir = tempfile::tempdir().expect("tempdir");
    let session = ViewerSession::open(
        dir.path().join("missing.sock"),
        "cast".into(),
        HumanLeases::default(),
    );
    assert!(!session.controlling());
    // Hovering is not an attempt to use the guest.
    session.send(AgentRequest::Move { x: 1, y: 1 });
    assert!(session.state().view_only_hint_at.is_none());
    session.send(AgentRequest::Type { text: "a".into() });
    assert!(session.state().view_only_hint_at.is_some());
}

#[test]
fn an_unreachable_broker_is_reported() {
    let dir = tempfile::tempdir().expect("tempdir");
    let session = ViewerSession::open(
        dir.path().join("missing.sock"),
        "cast".into(),
        HumanLeases::default(),
    );
    let deadline = Instant::now() + Duration::from_secs(5);
    while matches!(session.state().status, ViewerStatus::Connecting) && Instant::now() < deadline {
        thread::sleep(Duration::from_millis(20));
    }
    assert!(matches!(session.state().status, ViewerStatus::Failed(_)));
}

#[test]
fn only_an_agent_refusing_the_op_falls_back_to_screenshots() {
    let refused = |refusal| {
        sheprd_machine_broker_client::Error::Agent(agent::Error::Refused {
            refusal,
            message: "unknown op".into(),
        })
    };
    assert!(is_unknown_op(&refused(agent::Refusal::Invalid)));
    assert!(is_unknown_op(&refused(agent::Refusal::Unsupported)));
    assert!(!is_unknown_op(&refused(agent::Refusal::ScreenRecording)));
    assert!(!is_unknown_op(
        &sheprd_machine_broker_client::Error::Protocol("x")
    ));
}

#[test]
fn only_jpeg_frames_of_a_real_screen_size_are_shown() {
    assert!(is_jpeg(&[0xFF, 0xD8, 0xFF, 0xE0, 0]));
    assert!(!is_jpeg(b"\x89PNG\r\n\x1a\n"));
    assert!(!is_jpeg(b"II*\0")); // TIFF
    assert!(!is_jpeg(&[0xFF, 0xD8]));
    assert!(valid_screen_size(2560, 1440));
    assert!(!valid_screen_size(0, 1440));
    assert!(!valid_screen_size(2560, 16_385));
}

#[test]
fn closing_drops_the_rest_of_a_batch() {
    let stop = AtomicBool::new(false);
    let mut posted = Vec::new();
    let batch = vec![
        AgentRequest::Type { text: "a".into() },
        AgentRequest::Type { text: "b".into() },
        AgentRequest::Type { text: "c".into() },
    ];
    deliver(batch, &stop, |request| {
        posted.push(request);
        // The window closes while the first request is with the broker.
        stop.store(true, Ordering::Release);
    });
    assert_eq!(posted, vec![AgentRequest::Type { text: "a".into() }]);
}
