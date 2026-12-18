#![allow(clippy::unwrap_used)]
use super::*;
use crate::sidebar::layout_tests::fixture_window;
use gpui::TestAppContext;

fn mcp(client: Option<&str>) -> Via {
    Via::Mcp {
        client: client.map(str::to_owned),
        session: None,
    }
}

fn relayed(via: Option<Via>, op: TabOp) -> Request {
    Request::Tab(crate::control::protocol::Call {
        caller: Caller {
            via,
            ..Caller::default()
        },
        op,
    })
}

fn mcp_request(client: Option<&str>) -> Request {
    relayed(Some(mcp(client)), TabOp::Devices)
}

fn code(response: Option<Response>) -> Option<ErrorCode> {
    match response {
        Some(Response::Error { code, .. }) => Some(code),
        Some(other) => panic!("expected a refusal, got {other:?}"),
        None => None,
    }
}

#[gpui::test]
fn a_name_no_dialog_could_show_is_refused_whatever_the_switch(cx: &mut TestAppContext) {
    cx.update(|cx| {
        let long = "x".repeat(crate::control::protocol::MAX_CLIENT_NAME + 1);
        assert_eq!(
            code(refusal(&mcp_request(Some(&long)), cx)),
            Some(ErrorCode::InvalidRequest)
        );
        assert_eq!(
            code(refusal(&mcp_request(Some("a\u{7}b")), cx)),
            Some(ErrorCode::InvalidRequest)
        );
    });
}

#[cfg(feature = "mcp")]
#[gpui::test]
fn mcp_requests_are_refused_without_a_window_to_read_the_switch_from(cx: &mut TestAppContext) {
    cx.update(|cx| {
        assert_eq!(
            code(refusal(&mcp_request(None), cx)),
            Some(ErrorCode::NoWindow)
        );
    });
}

#[cfg(feature = "mcp")]
#[gpui::test]
fn mcp_requests_follow_the_switch(cx: &mut TestAppContext) {
    let (view, cx) = cx.add_window_view(fixture_window);
    assert!(
        view.read_with(cx, |view, _| !view.config.features.mcp),
        "off by default"
    );
    // The app's own context: a window context would hold the window read.
    cx.cx.update(|cx| {
        assert_eq!(
            code(refusal(&mcp_request(Some("Cursor")), cx)),
            Some(ErrorCode::Unsupported)
        );
    });
    view.update(cx, |view, _| view.config.features.mcp = true);
    cx.cx.update(|cx| {
        assert_eq!(code(refusal(&mcp_request(Some("Cursor")), cx)), None);
        assert_eq!(code(refusal(&mcp_request(None), cx)), None);
    });
}

#[cfg(not(feature = "mcp"))]
#[gpui::test]
fn a_build_without_mcp_refuses_it(cx: &mut TestAppContext) {
    cx.update(|cx| {
        assert_eq!(
            code(refusal(&mcp_request(None), cx)),
            Some(ErrorCode::Unsupported)
        );
    });
}

#[gpui::test]
fn a_dialog_an_mcp_client_opened_names_it_and_a_direct_one_does_not(cx: &mut TestAppContext) {
    let (view, cx) = cx.add_window_view(fixture_window);
    let flash = |view: &gpui::Entity<SheprdWindow>, cx: &mut gpui::VisualTestContext| {
        view.read_with(cx, |view, _| {
            view.flash.as_ref().map(|(flash, _)| flash.text.to_string())
        })
    };
    view.update(cx, |view, cx| announce(view, &Caller::default(), cx));
    assert_eq!(flash(&view, cx), None);
    let relayed = Caller {
        via: Some(mcp(Some("Cursor"))),
        ..Caller::default()
    };
    view.update(cx, |view, cx| announce(view, &relayed, cx));
    let text = flash(&view, cx).unwrap();
    assert!(text.contains("Cursor") && text.contains("MCP"), "{text}");
    let nameless = Caller {
        via: Some(mcp(None)),
        ..Caller::default()
    };
    view.update(cx, |view, cx| announce(view, &nameless, cx));
    assert!(flash(&view, cx).unwrap().contains("An MCP client"));
}

fn lent(op: TabOp) -> Request {
    relayed(
        Some(Via::Lend {
            borrower: "studio".to_owned(),
            owner: "pane:1".to_owned(),
        }),
        op,
    )
}

#[gpui::test]
fn another_computer_asks_only_for_virtual_mac_work(cx: &mut TestAppContext) {
    cx.update(|cx| {
        assert_eq!(
            code(super::lent(&lent(TabOp::Devices), cx)),
            Some(ErrorCode::InvalidRequest)
        );
        let open = TabOp::Machine {
            name: "default".to_owned(),
        };
        assert_eq!(
            code(super::lent(&lent(open), cx)),
            Some(ErrorCode::InvalidRequest)
        );
        assert_eq!(code(super::lent(&lent(TabOp::MachineList), cx)), None);
        let start = TabOp::MachineStart {
            name: "default".to_owned(),
        };
        assert_eq!(code(super::lent(&lent(start), cx)), None);
    });
}

#[gpui::test]
fn lending_off_leaves_only_listing_and_releasing(cx: &mut TestAppContext) {
    let (view, cx) = cx.add_window_view(fixture_window);
    view.update(cx, |view, _| view.config.machine.lend = false);
    cx.cx.update(|cx| {
        let start = TabOp::MachineStart {
            name: "default".to_owned(),
        };
        assert_eq!(
            code(super::lent(&lent(start), cx)),
            Some(ErrorCode::Unsupported)
        );
        let release = TabOp::MachineRelease {
            name: "default".to_owned(),
        };
        assert_eq!(code(super::lent(&lent(release), cx)), None);
    });
}

#[cfg(feature = "mcp")]
#[gpui::test]
fn mcp_machine_work_follows_its_own_switch(cx: &mut TestAppContext) {
    let (view, cx) = cx.add_window_view(fixture_window);
    let agent = || TabOp::MachineAgent {
        name: "default".to_owned(),
    };
    view.update(cx, |view, _| view.config.features.mcp = true);
    cx.cx.update(|cx| {
        assert_eq!(
            code(mcp_machines(&relayed(Some(mcp(None)), agent()), cx)),
            Some(ErrorCode::Unsupported),
            "off by default"
        );
        // Other MCP requests, and the person's own, are not this switch's.
        assert_eq!(
            code(mcp_machines(&relayed(Some(mcp(None)), TabOp::Devices), cx)),
            None
        );
        assert_eq!(code(mcp_machines(&relayed(None, agent()), cx)), None);
    });
    view.update(cx, |view, _| view.config.features.mcp_machines = true);
    cx.cx.update(|cx| {
        assert_eq!(
            code(mcp_machines(&relayed(Some(mcp(None)), agent()), cx)),
            None
        );
    });
}

#[cfg(feature = "mcp")]
#[gpui::test]
fn disabling_mcp_or_mcp_machines_still_allows_an_owner_to_release_its_claim(
    cx: &mut TestAppContext,
) {
    let (view, cx) = cx.add_window_view(fixture_window);
    let session = |id: &str| Via::Mcp {
        client: None,
        session: Some(id.to_owned()),
    };
    let owner_caller = Caller {
        via: Some(session("owner-session")),
        ..Caller::default()
    };
    cx.cx.update(|cx| {
        super::super::tabs::seed_machine_reservation_for_test(&owner_caller, "dev", cx);
    });
    let release_dev = |via: Via| {
        relayed(
            Some(via),
            TabOp::MachineRelease {
                name: "dev".to_owned(),
            },
        )
    };
    let release_other = relayed(
        Some(session("owner-session")),
        TabOp::MachineRelease {
            name: "other".to_owned(),
        },
    );
    let agent_dev = relayed(
        Some(session("owner-session")),
        TabOp::MachineAgent {
            name: "dev".to_owned(),
        },
    );

    // `mcp` on, `mcp_machines` off: owner may release its own claim, nothing else.
    view.update(cx, |view, _| {
        view.config.features.mcp = true;
        view.config.features.mcp_machines = false;
    });
    cx.cx.update(|cx| {
        let own = release_dev(session("owner-session"));
        assert_eq!(code(refusal(&own, cx)), None);
        assert_eq!(code(mcp_machines(&own, cx)), None);
        assert_eq!(
            code(mcp_machines(&release_dev(session("other-session")), cx)),
            Some(ErrorCode::Unsupported)
        );
        assert_eq!(
            code(mcp_machines(&release_other, cx)),
            Some(ErrorCode::Unsupported)
        );
        assert_eq!(
            code(mcp_machines(&agent_dev, cx)),
            Some(ErrorCode::Unsupported)
        );
    });

    // Both `mcp` and `mcp_machines` off: owner may still release its own claim.
    view.update(cx, |view, _| {
        view.config.features.mcp = false;
        view.config.features.mcp_machines = false;
    });
    cx.cx.update(|cx| {
        let own = release_dev(session("owner-session"));
        assert_eq!(code(refusal(&own, cx)), None);
        assert_eq!(code(mcp_machines(&own, cx)), None);
        assert_eq!(
            code(refusal(&release_dev(session("other-session")), cx)),
            Some(ErrorCode::Unsupported)
        );
        assert_eq!(
            code(refusal(&release_other, cx)),
            Some(ErrorCode::Unsupported)
        );
        assert_eq!(code(refusal(&agent_dev, cx)), Some(ErrorCode::Unsupported));
    });
}

#[cfg(feature = "mcp")]
#[gpui::test]
fn borrowed_machine_work_is_gated_by_mcp_machines_and_allows_owned_release(
    cx: &mut TestAppContext,
) {
    let (view, cx) = cx.add_window_view(fixture_window);
    let session = |id: &str| Via::Mcp {
        client: Some("Cursor".to_owned()),
        session: Some(id.to_owned()),
    };
    let owner_caller = Caller {
        via: Some(session("owner-remote")),
        ..Caller::default()
    };
    let on_host = |via: Via, op: TabOp| {
        relayed(
            Some(via),
            TabOp::MachineOn {
                host: "Mac Studio".to_owned(),
                request: Box::new(op),
            },
        )
    };
    let list_remote = on_host(session("owner-remote"), TabOp::MachineList);
    let release_remote = |id: &str| {
        on_host(
            session(id),
            TabOp::MachineRelease {
                name: "dev".to_owned(),
            },
        )
    };

    view.update(cx, |view, _| {
        view.config.features.mcp = true;
        view.config.features.mcp_machines = false;
    });
    cx.cx.update(|cx| {
        assert_eq!(
            code(mcp_machines(&list_remote, cx)),
            Some(ErrorCode::Unsupported),
            "MachineOn must not bypass mcp_machines"
        );
        assert_eq!(
            code(mcp_machines(&release_remote("owner-remote"), cx)),
            Some(ErrorCode::Unsupported),
            "unclaimed remote release stays refused"
        );
        super::super::tabs::seed_remote_machine_reservation_for_test(
            &owner_caller,
            "studio-id",
            "Mac Studio",
            "dev",
            cx,
        );
        assert_eq!(code(refusal(&release_remote("owner-remote"), cx)), None);
        assert_eq!(
            code(mcp_machines(&release_remote("owner-remote"), cx)),
            None
        );
        assert_eq!(
            code(mcp_machines(&release_remote("other-session"), cx)),
            Some(ErrorCode::Unsupported)
        );
    });

    // Turning `mcp` off too still allows the owner to release its remote claim.
    view.update(cx, |view, _| view.config.features.mcp = false);
    cx.cx.update(|cx| {
        assert_eq!(code(refusal(&release_remote("owner-remote"), cx)), None);
        assert_eq!(
            code(mcp_machines(&release_remote("owner-remote"), cx)),
            None
        );
        assert_eq!(
            code(refusal(&list_remote, cx)),
            Some(ErrorCode::Unsupported)
        );
    });
}
