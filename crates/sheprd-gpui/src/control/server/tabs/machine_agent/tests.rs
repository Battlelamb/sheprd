#![allow(clippy::panic)]
use super::*;

fn exec(status: Option<i32>, timed_out: bool) -> agent::Exec {
    agent::Exec {
        status,
        stdout: "partial\n".into(),
        stderr: String::new(),
        truncated: false,
        timed_out,
    }
}

/// A command the agent stopped at its timeout answers as `cloud exec`
/// does, exit status 7, rather than as a command a signal ended.
#[test]
fn a_command_stopped_at_its_timeout_reports_a_timeout() {
    match executed("vm".into(), exec(None, true), 2) {
        Response::Error { code, message } => {
            assert_eq!(code, ErrorCode::Timeout);
            assert!(message.contains("2 seconds"), "{message}");
        }
        other => panic!("{other:?}"),
    }
}

#[test]
fn a_finished_command_hands_back_its_status_and_output() {
    let Response::Tab {
        reply: Reply::MachineExec(info),
    } = executed("vm".into(), exec(Some(3), false), 2)
    else {
        panic!("not an exec reply");
    };
    assert_eq!(info.status, Some(3));
    assert_eq!(info.stdout, "partial\n");
    assert_eq!(info.device, "vm");
}

#[test]
fn only_a_borrowers_peek_skips_the_claim() {
    let peek = TabOp::MachinePeek {
        name: "default".to_owned(),
        path: "/tmp/x.png".to_owned(),
    };
    let lent = Caller {
        via: Some(crate::control::protocol::Via::Lend {
            borrower: "studio".to_owned(),
            owner: "a person watching".to_owned(),
        }),
        ..Caller::default()
    };
    assert!(!needs_claim(&lent, &peek));
    assert!(needs_claim(&Caller::default(), &peek));
    let shot = TabOp::MachineScreenshot {
        name: "default".to_owned(),
        path: "/tmp/x.png".to_owned(),
    };
    assert!(needs_claim(&lent, &shot));
}

#[test]
fn scroll_bounds_reject_i32_min_without_overflow() {
    for (delta_x, delta_y) in [(i32::MIN, 0), (0, i32::MIN), (101, 0), (0, 0)] {
        let work = Work::Post(Request::Scroll {
            x: 10,
            y: 20,
            delta_x,
            delta_y,
        });
        assert!(work.check().is_err(), "{delta_x}, {delta_y}");
    }
    let valid = Work::Post(Request::Scroll {
        x: 10,
        y: 20,
        delta_x: -100,
        delta_y: 100,
    });
    assert!(valid.check().is_ok());
}

#[gpui::test]
async fn wait_settles_on_matching_consecutive_frames(cx: &mut gpui::TestAppContext) {
    let hashes = std::rc::Rc::new(std::cell::RefCell::new(
        ["a", "b", "b"].into_iter().map(str::to_owned),
    ));
    let response = poll_until_settled(
        Duration::from_secs(5),
        Duration::from_millis(1),
        5,
        || true,
        move |_, cx| {
            let hash = hashes.borrow_mut().next().unwrap_or_else(|| "b".to_owned());
            cx.background_executor().spawn(async move {
                Ok(crate::machine::remote::frame::Frame {
                    hash,
                    width: 1280,
                    height: 800,
                    jpeg: None,
                })
            })
        },
        &mut cx.to_async(),
    )
    .await;
    match response {
        Some(Response::Tab {
            reply:
                Reply::MachineWait {
                    hash,
                    width,
                    height,
                    ..
                },
        }) => {
            assert_eq!(hash, "b");
            assert_eq!((width, height), (1280, 800));
        }
        other => panic!("expected MachineWait reply, got {other:?}"),
    }
}

#[gpui::test]
async fn wait_races_slow_capture_against_its_timeout(cx: &mut gpui::TestAppContext) {
    let response = poll_until_settled(
        Duration::from_millis(50),
        Duration::from_millis(10),
        1,
        || true,
        |_, cx| {
            let timer = cx.background_executor().timer(Duration::from_secs(30));
            cx.background_executor().spawn(async move {
                timer.await;
                Ok(crate::machine::remote::frame::Frame {
                    hash: "late".to_owned(),
                    width: 1280,
                    height: 800,
                    jpeg: None,
                })
            })
        },
        &mut cx.to_async(),
    )
    .await;
    match response {
        Some(Response::Error { code, message }) => {
            assert_eq!(code, ErrorCode::Timeout);
            assert!(message.contains("1 seconds"), "{message}");
        }
        other => panic!("expected Timeout error, got {other:?}"),
    }
}
