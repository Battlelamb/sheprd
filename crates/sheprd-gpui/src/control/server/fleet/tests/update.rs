//! `fleet update`: refuses outside a fleet or on daemon error, and validates
//! the fleet view before asking the window.
use super::*;

#[test]
fn fleet_update_view_rejects_errors_and_no_fleet() {
    assert!(matches!(
        fleet_update_view(None, Some("down".into())),
        Err(Response::Error {
            code: ErrorCode::Failed,
            ..
        })
    ));
    assert!(matches!(
        fleet_update_view(None, None),
        Err(Response::Error {
            code: ErrorCode::NotFound,
            ..
        })
    ));
    let v = view();
    assert_eq!(fleet_update_view(Some(&v), None).unwrap(), &v);
}

#[gpui::test]
fn mcp_fleet_update_announces_when_dialog_opens(cx: &mut gpui::TestAppContext) {
    use crate::{
        automations::{Machine, Wanted},
        control::protocol::{Caller, Via},
        endpoint::Endpoint,
        menu::Page,
        remote_update::{Phase, Remote},
        sidebar::layout_tests::fixture_window,
        teleport::Host,
    };

    let (win, cx) = cx.add_window_view(fixture_window);
    let mut fleet_view = view();
    let host_id = "bb".repeat(32);
    fleet_view.hosts.push(HostView {
        direct_target: None,
        id: host_id.clone(),
        name: "Studio".into(),
        kind: HostKind::Member,
        user: "me".into(),
        added_by: "b2".into(),
        grants: vec!["a1".into()],
        relays: Vec::new(),
        target: Some("me@r-studio.sheprd.invalid".into()),
        ssh_host_keys: Vec::new(),
        rev: 1,
        held: false,
        flagged: false,
    });

    let endpoint_id = format!("ssh:{}", crate::fleet::saved::device_id(&host_id).unwrap());
    let connect = sheprd_client::ConnectTarget::Ssh {
        target: "me@r-studio.sheprd.invalid".into(),
        session: "default".into(),
    };
    win.update(cx, |view, _| {
        let mut endpoint =
            Endpoint::new(endpoint_id.clone(), "Studio".into(), connect.clone(), true);
        endpoint.never_connect();
        endpoint.live.status = crate::state::ConnectionStatus::Connected;
        endpoint.live.snapshot = view.live.snapshot.clone();
        view.endpoints.push(endpoint);
        view.remote_updates.install_for_test(
            Wanted {
                machine: Machine::of(&connect).unwrap(),
                label: "Studio".into(),
                endpoint: Some(endpoint_id),
                host: Host::new(&connect).unwrap(),
            },
            Ok(Remote {
                phase: Phase::Offered,
                latest: Some("20261109.2".into()),
                current: Some("20261101.1".into()),
                detail: None,
            }),
        );
    });

    let mcp_caller = Caller {
        via: Some(Via::Mcp {
            client: Some("Cursor".into()),
            session: None,
        }),
        ..Caller::default()
    };
    let response = cx
        .cx
        .update(|cx| ask_fleet_update(&mcp_caller, &fleet_view, cx));
    assert!(!matches!(response, Response::Error { .. }), "{response:?}");
    win.read_with(cx, |view, _| {
        assert_eq!(view.menu.page, Some(Page::RemoteUpdate));
        let flash = view
            .flash
            .as_ref()
            .map(|(flash, _)| flash.text.to_string())
            .unwrap();
        assert!(flash.contains("Cursor") && flash.contains("MCP"), "{flash}");
    });
}
