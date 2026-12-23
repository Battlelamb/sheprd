#![allow(clippy::unwrap_used)]

use crate::{
    browser::scope,
    chat::{Route, Surface, Target},
    core_terminals::Host,
    devices_overview::Link,
    endpoint::Endpoint,
    sidebar::layout_tests::fixture_window,
    state::ConnectionStatus,
};
use gpui::TestAppContext;
use sheprd_backend::TerminalId;
use sheprd_chat_protocol::{ChatService, EndpointId};
use sheprd_client::ConnectTarget;
use std::time::Instant;

fn window_with_remote(
    cx: &mut TestAppContext,
) -> (
    gpui::Entity<crate::SheprdWindow>,
    &mut gpui::VisualTestContext,
) {
    cx.add_window_view(|window, cx| {
        crate::bind_keys(cx);
        let mut view = fixture_window(window, cx);
        view.live.status = ConnectionStatus::Disconnected;
        view.endpoints[0].connection.target = ConnectTarget::Local;
        view.endpoints[0].live.status = ConnectionStatus::Disconnected;
        let mut remote = Endpoint::new(
            "ssh:box".into(),
            "box".into(),
            ConnectTarget::Ssh {
                target: "box.example".into(),
                session: "default".into(),
            },
            true,
        );
        remote.live.status = ConnectionStatus::Disconnected;
        view.endpoints.push(remote);
        view
    })
}

#[cfg(unix)]
#[gpui::test]
fn herdr_2_core_marks_a_host_online_without_herdr_1(cx: &mut TestAppContext) {
    let (view, cx) = window_with_remote(cx);
    let dir = tempfile::tempdir_in("/tmp").unwrap();

    cx.update(|_, cx| {
        view.update(cx, |view, cx| {
            let host = Host::of(&scope(&view.endpoints[1]));
            assert!(!view.endpoint_online(0));
            assert!(!view.endpoint_online(1));
            assert_ne!(view.endpoint_status(1), "online");
            assert_ne!(view.overview_devices()[1].link, Link::Online);

            // Connect only herdr-core (Herdr 2) on the remote host while Herdr 1 stays disconnected.
            view.connect_idle_core_for_test(&host, dir.path());

            assert!(!view.endpoint_online(0));
            assert!(view.endpoint_online(1));
            assert!(view.host_online(&view.endpoints[1]));
            assert_eq!(view.endpoint_status(1), "online");
            assert_eq!(view.control_hosts(cx)[1].status, "online");
            assert_eq!(view.overview_devices()[1].link, Link::Online);

            let picker = view.hosted_device_picker();
            assert_eq!(picker["footer"]["connected"], serde_json::json!(true));

            // A paused/disabled device stays offline even if a backend still answers.
            view.endpoints[1].enabled = false;
            assert!(!view.endpoint_online(1));
            assert_eq!(view.endpoint_status(1), "disabled");
        });
    });
}

#[gpui::test]
fn tmux_marks_local_and_remote_hosts_online_without_herdr(cx: &mut TestAppContext) {
    let (view, cx) = window_with_remote(cx);

    cx.update(|_, cx| {
        view.update(cx, |view, cx| {
            let remote = Host::of(&scope(&view.endpoints[1]));
            assert!(!view.endpoint_online(0));
            assert!(!view.endpoint_online(1));

            view.core_terminals
                .set_tmux_available_for_test(&Host::Local, true);
            assert!(view.endpoint_online(0));
            assert!(!view.endpoint_online(1));
            assert_eq!(view.control_hosts(cx)[0].status, "online");
            assert_eq!(view.overview_devices()[0].link, Link::Online);

            // Register the remote host entry and mark tmux available on it.
            view.ensure_core_host_for_test(&remote);
            view.core_terminals
                .set_tmux_available_for_test(&remote, true);
            assert!(view.endpoint_online(1));
            assert_eq!(view.control_hosts(cx)[1].status, "online");
            assert_eq!(view.overview_devices()[1].link, Link::Online);

            view.core_terminals
                .set_tmux_available_for_test(&remote, false);
            assert!(!view.endpoint_online(1));
        });
    });
}

#[gpui::test]
fn closing_the_last_remote_tmux_tab_clears_stale_tmux_online_status(cx: &mut TestAppContext) {
    let (view, cx) = window_with_remote(cx);

    cx.update(|_, cx| {
        view.update(cx, |view, cx| {
            let remote = Host::of(&scope(&view.endpoints[1]));
            view.ensure_core_host_for_test(&remote);
            view.core_terminals
                .set_tmux_available_for_test(&remote, true);
            assert!(view.endpoint_online(1));

            // With no tmux tabs remaining on the remote host (and no connected core),
            // polling clears the stale tmux reachability flag so an unreachable host
            // does not remain green indefinitely.
            assert!(
                view.core_terminals
                    .poll_infos_for_test(Instant::now(), false)
            );
            assert!(!view.endpoint_online(1));
            assert_ne!(view.control_hosts(cx)[1].status, "online");
            assert_ne!(view.overview_devices()[1].link, Link::Online);
        });
    });
}

#[gpui::test]
fn attached_t3_code_chat_marks_its_host_online_without_herdr_or_tmux(cx: &mut TestAppContext) {
    let (view, cx) = window_with_remote(cx);
    let terminal = TerminalId::new("t1").unwrap();

    let _guard = cx.update(|_, cx| {
        view.update(cx, |view, cx| {
            let remote = Host::of(&scope(&view.endpoints[1]));
            let target = Target {
                endpoint: "0123456789abcdef0123456789abcdef"
                    .parse::<EndpointId>()
                    .unwrap(),
                existing: None,
                pane_id: crate::chat::core_pane::key_on(&remote, &terminal),
                route: Route::Ssh("box.example".into()),
                surface: Surface::RemoteCore {
                    host: remote,
                    terminal,
                },
            };
            assert!(!view.endpoint_online(0));
            assert!(!view.endpoint_online(1));

            let guard = view
                .chats
                .attach_for_test(target, Some(ChatService::T3Code));

            assert!(!view.endpoint_online(0));
            assert!(view.endpoint_online(1));
            assert_eq!(view.endpoint_status(1), "online");
            assert_eq!(view.control_hosts(cx)[1].status, "online");
            assert_eq!(view.overview_devices()[1].link, Link::Online);
            guard
        })
    });
}

#[gpui::test]
fn forwarded_socket_does_not_borrow_local_backend_status(cx: &mut TestAppContext) {
    let (view, cx) = cx.add_window_view(|window, cx| {
        crate::bind_keys(cx);
        let mut view = fixture_window(window, cx);
        view.live.status = ConnectionStatus::Disconnected;
        view.endpoints[0].connection.target =
            ConnectTarget::Socket("/tmp/forwarded-remote.sock".into());
        view.endpoints[0].live.status = ConnectionStatus::Disconnected;
        view
    });
    #[cfg(unix)]
    let dir = tempfile::tempdir_in("/tmp").unwrap();
    let terminal = TerminalId::new("t1").unwrap();

    let _guard = cx.update(|_, cx| {
        view.update(cx, |view, cx| {
            #[cfg(unix)]
            view.connect_idle_core_for_test(&Host::Local, dir.path());
            view.core_terminals
                .set_tmux_available_for_test(&Host::Local, true);
            let target = Target {
                endpoint: "0123456789abcdef0123456789abcdef"
                    .parse::<EndpointId>()
                    .unwrap(),
                existing: None,
                pane_id: crate::chat::core_pane::key(&terminal),
                route: Route::Local,
                surface: Surface::Core(terminal),
            };
            let guard = view
                .chats
                .attach_for_test(target, Some(ChatService::T3Code));

            // A disconnected explicit socket may forward another computer's daemon,
            // so local core, tmux, and local chats must not make it appear online.
            assert!(!view.endpoint_online(0));
            assert_ne!(view.endpoint_status(0), "online");
            assert_ne!(view.control_hosts(cx)[0].status, "online");
            assert_ne!(view.overview_devices()[0].link, Link::Online);

            // Once the socket's own daemon connects, it is online.
            view.live.status = ConnectionStatus::Connected;
            assert!(view.endpoint_online(0));
            assert_eq!(view.endpoint_status(0), "online");
            assert_eq!(view.overview_devices()[0].link, Link::Online);
            guard
        })
    });
}

#[gpui::test]
fn herdr_1_remains_supported_for_online_status(cx: &mut TestAppContext) {
    let (view, cx) = window_with_remote(cx);

    cx.update(|_, cx| {
        view.update(cx, |view, cx| {
            assert!(!view.endpoint_online(0));
            assert!(!view.endpoint_online(1));

            view.live.status = ConnectionStatus::Connected;
            assert!(view.endpoint_online(0));
            assert!(!view.endpoint_online(1));
            assert_eq!(view.control_hosts(cx)[0].status, "online");

            view.endpoints[1].live.status = ConnectionStatus::Connected;
            assert!(view.endpoint_online(1));
            assert_eq!(view.control_hosts(cx)[1].status, "online");
        });
    });
}
