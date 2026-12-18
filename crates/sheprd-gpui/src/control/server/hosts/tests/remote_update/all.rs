//! `host update --all`: opens one batch confirmation for every connected
//! machine running Sheprd and this computer, and starts nothing until the user
//! confirms.
use super::*;
use crate::control::server::hosts::update::ask_all;
use crate::remote_update::Scope;

fn run_all(view: &Entity<SheprdWindow>, cx: &mut VisualTestContext) -> Response {
    cx.update(|window, cx| view.update(cx, |view, cx| ask_all(view, window, cx)))
}

#[gpui::test]
fn host_update_all_opens_batch_confirmation_and_starts_nothing(cx: &mut TestAppContext) {
    let (view, cx) = window(cx);
    install(&view, cx, Ok(read(Phase::Offered)));
    let response = run_all(&view, cx);
    let Response::Host {
        reply: Reply::UpdateAll { targets, .. },
    } = &response
    else {
        panic!("{response:?}");
    };
    assert_eq!(targets.len(), 1);
    assert_eq!(targets[0].host, "Studio");
    assert_eq!(targets[0].latest.as_deref(), Some("20261109.2"));
    assert!(targets[0].offered);
    view.read_with(cx, |view, _| {
        assert_eq!(view.menu.page, Some(Page::RemoteUpdate));
        assert!(matches!(
            &view.remote_updates.dialog,
            Some(Dialog::All(batch)) if batch.scope == Scope::Everywhere && batch.items.len() == 1
        ));
        let machine = Machine::Ssh("studio".into());
        assert!(matches!(
            view.remote_updates.host(&machine).unwrap().pill(),
            Some(crate::remote_update::Pill::Offered { .. })
        ));
    });
    // Refused while already open.
    assert_eq!(error_code(&run_all(&view, cx)), Some(ErrorCode::WindowBusy));
}

#[gpui::test]
fn host_update_all_with_nothing_eligible_opens_nothing(cx: &mut TestAppContext) {
    let (view, cx) = window(cx);
    install(&view, cx, Err(Error::NotRunning));
    let response = run_all(&view, cx);
    let Response::Host {
        reply: Reply::UpdateAll { targets, skipped },
    } = &response
    else {
        panic!("{response:?}");
    };
    assert!(targets.is_empty());
    assert!(skipped.iter().any(|s| s.host == "Studio"));
    view.read_with(cx, |view, _| assert_eq!(view.menu.page, None));
}

#[gpui::test]
fn mcp_host_update_and_update_all_announce_in_window(cx: &mut TestAppContext) {
    use crate::control::protocol::{Call, Request, Via, hosts::HostOp};
    use crate::control::server::{Watches, socket};

    let (view, cx) = window(cx);
    install(&view, cx, Ok(read(Phase::Offered)));
    let address = socket::test_address();
    let server = socket::Server::bind(&address.path).unwrap();
    let mcp_caller = Caller {
        via: Some(Via::Mcp {
            client: Some("Cursor".into()),
            session: None,
        }),
        ..Caller::default()
    };

    for op in [
        HostOp::UpdateAll,
        HostOp::Update {
            host: Some("Studio".into()),
        },
    ] {
        let call = Call {
            caller: mcp_caller.clone(),
            op,
        };
        let path = server.path().to_owned();
        let req = Request::Host(call.clone());
        let handle = std::thread::spawn(move || socket::call(&path, &req));
        let incoming = server.next().unwrap();
        let mut watches = Watches::default();
        cx.cx.update(|cx| serve(call, incoming, &mut watches, cx));
        let response = handle.join().unwrap().unwrap();
        assert!(!matches!(response, Response::Error { .. }), "{response:?}");
        view.read_with(cx, |view, _| {
            assert_eq!(view.menu.page, Some(Page::RemoteUpdate));
            let flash = view
                .flash
                .as_ref()
                .map(|(flash, _)| flash.text.to_string())
                .unwrap();
            assert!(flash.contains("Cursor") && flash.contains("MCP"), "{flash}");
        });
        cx.update(|window, cx| {
            view.update(cx, |view, cx| {
                view.dismiss_menu(window, cx);
                view.flash = None;
            });
        });
    }
}
