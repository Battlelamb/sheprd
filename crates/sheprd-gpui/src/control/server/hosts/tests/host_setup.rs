//! `host setup`: opens the window that sets up every other host, reading
//! them before anything installs, and leaves the main window free.
use super::*;
use crate::control::protocol::hosts::Reply;
use crate::control::server::hosts::update::ask_setup;

fn ssh(view: &mut SheprdWindow, id: &str, label: &str, target: &str, enabled: bool) {
    let mut endpoint = crate::endpoint::Endpoint::new(
        id.into(),
        label.into(),
        sheprd_client::ConnectTarget::Ssh {
            target: target.into(),
            session: "default".into(),
        },
        enabled,
    );
    endpoint.never_connect();
    view.endpoints.push(endpoint);
}

#[gpui::test]
fn host_setup_opens_a_window_for_each_enabled_host_once(cx: &mut TestAppContext) {
    let (view, cx) = window(cx);
    view.update(cx, |view, _| {
        ssh(view, "ssh:studio", "Studio", "studio", true);
        // Another session of the same machine is the same host.
        ssh(view, "ssh:studio-2", "Studio 2", "studio", true);
        ssh(view, "ssh:paused", "Paused", "paused", false);
    });
    let response = cx.update(|window, cx| view.update(cx, |view, cx| ask_setup(view, window, cx)));
    let Response::Host {
        reply: Reply::Setup { hosts },
    } = &response
    else {
        panic!("{response:?}");
    };
    assert_eq!(hosts, &["Studio".to_owned()]);
    // The window opens beside the main one, which keeps no dialog open.
    view.read_with(cx, |view, _| assert_eq!(view.menu.page, None));
    // Only until the window opens: the host is not read yet.
    let setup = loop {
        if let Some(setup) = cx.update(|_, cx| crate::host_setup::opened(cx)) {
            break setup;
        }
        assert!(cx.executor().tick(), "the setup window never opened");
    };
    cx.update(|_, cx| {
        let setup = setup.read(cx).unwrap();
        let run = setup.run.as_ref().unwrap();
        assert_eq!(run.stage, crate::host_setup::Stage::Checking);
        assert_eq!(run.hosts.len(), 1);
    });
    // Asking again brings up the same window rather than another.
    let again = cx.update(|window, cx| view.update(cx, |view, cx| ask_setup(view, window, cx)));
    assert!(matches!(
        again,
        Response::Host {
            reply: Reply::Setup { .. }
        }
    ));
    assert_eq!(
        cx.update(|_, cx| crate::host_setup::opened(cx)),
        Some(setup)
    );
    // Closing it ends the setup before any host is read.
    cx.update(|_, cx| setup.update(cx, |_, window, _| window.remove_window()))
        .unwrap();
}
