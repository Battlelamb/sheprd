//! A terminal a phone started on a saved SSH host, whose core this window
//! only reads, lands in a tab of that host's workspace.

use super::{listed, tabs_of, window};
use crate::{
    SheprdWindow,
    browser::{Scope, Store},
    core_terminals::{Error, Host, Hub, spaces::Shared},
    sidebar::layout_tests::snapshot,
};
use gpui::{Entity, TestAppContext, VisualTestContext};
use sheprd_backend::TerminalInfo;
use sheprd_client::ConnectTarget;
use std::{
    sync::Arc,
    time::{Duration, Instant},
};

const REMOTE: &str = "ssh:box";

fn host() -> Host {
    Host::Remote(Scope::endpoint(REMOTE))
}

/// A window on this computer, which has no workspaces, with a saved SSH host
/// following `session`, whose Herdr 1 has `w0` and `w1`.
fn remote_window<'a>(
    session: &str,
    cx: &'a mut TestAppContext,
) -> (Entity<SheprdWindow>, &'a mut VisualTestContext) {
    let (view, cx) = window(cx);
    let target = ConnectTarget::Ssh {
        target: "box".into(),
        session: session.into(),
    };
    cx.update(|_, cx| {
        view.update(cx, |view, _| {
            view.live.snapshot = None;
            let mut endpoint =
                crate::endpoint::Endpoint::new(REMOTE.into(), "Box".into(), target.clone(), true);
            endpoint.live.snapshot = Some(Arc::new(snapshot(2)));
            view.endpoints.push(endpoint);
            view.core_terminals.set_remote_hub_for_test(
                Scope::endpoint(REMOTE),
                target,
                Hub::with_join(|_| Err(Error::NotRemote)),
            );
        })
    });
    (view, cx)
}

fn report(view: &mut SheprdWindow, info: TerminalInfo) {
    view.core_terminals
        .infos_of_mut(&host())
        .unwrap()
        .insert(info);
}

#[gpui::test]
fn a_phones_chat_in_a_saved_hosts_herdr_1_workspace_gets_a_tab_there(cx: &mut TestAppContext) {
    let (view, cx) = remote_window("default", cx);
    cx.update(|_, cx| {
        view.update(cx, |view, cx| {
            report(view, listed("t5", Some("w1")));
            report(view, listed("t6", Some("gone")));
            // This computer's own `t5` is another terminal.
            view.core_terminals.infos.insert(listed("t5", None));
            view.adopt_labelled_terminals(true, cx);
            view.adopt_labelled_terminals(true, cx);
        });
        let scopes: Vec<_> = cx
            .global::<Store>()
            .tabs()
            .map(|tab| tab.scope.clone())
            .collect();
        assert_eq!(scopes, [Scope::endpoint(REMOTE)]);
    });
    assert_eq!(tabs_of(cx, "t5"), ["w1"]);
    assert!(tabs_of(cx, "t6").is_empty());
}

#[gpui::test]
fn work_for_another_session_of_a_saved_host_is_left_alone(cx: &mut TestAppContext) {
    let (view, cx) = remote_window("dev", cx);
    cx.update(|_, cx| {
        view.update(cx, |view, cx| {
            // The host's primary session has a `w1` of its own.
            report(view, listed("t5", Some("w1")));
            let mut dev = listed("t6", Some("w1"));
            dev.labels
                .insert(sheprd_session::SESSION_LABEL.to_owned(), "dev".to_owned());
            report(view, dev);
            view.adopt_labelled_terminals(true, cx);
        })
    });
    assert!(tabs_of(cx, "t5").is_empty());
    assert_eq!(tabs_of(cx, "t6"), ["w1"]);
}

#[gpui::test]
fn a_kept_workspace_gets_its_chat_whichever_session_its_host_follows(cx: &mut TestAppContext) {
    let (view, cx) = remote_window("dev", cx);
    let kept = cx.update(|_, cx| {
        let kept = Store::update(cx, |store| {
            store
                .keep_workspace(&Scope::endpoint(REMOTE), "api", "/code/api", false)
                .unwrap()
        });
        view.update(cx, |view, cx| {
            report(view, listed("t5", Some(&kept)));
            view.adopt_labelled_terminals(true, cx);
        });
        kept
    });
    assert_eq!(tabs_of(cx, "t5"), [kept]);
}

#[gpui::test]
fn a_saved_hosts_new_workspace_waits_for_its_daemon_to_share_it(cx: &mut TestAppContext) {
    let (view, cx) = remote_window("default", cx);
    let mut new = listed("t5", None);
    new.labels.insert(
        sheprd_session::NEW_WORKSPACE_LABEL.to_owned(),
        // The host's own kind of path, also on a Windows desktop.
        "/code/api".to_owned(),
    );
    // A pass over what is known, with the last read of the host's document
    // sent `asked` after the terminal was first seen.
    let started = Instant::now();
    let adopt = |asked: u64, cx: &mut VisualTestContext| {
        cx.update(|_, cx| {
            let asked = started + Duration::from_secs(asked);
            Shared::confirm_for_test(cx, host(), Scope::endpoint(REMOTE), asked);
            view.update(cx, |view, cx| view.adopt_labelled_terminals(true, cx));
        });
    };
    view.update(cx, |view, _| report(view, new));
    adopt(0, cx);
    // However long the read takes, one sent early proves nothing.
    view.update(cx, |view, _| {
        for seen in view.core_terminals.unsettled.values_mut() {
            *seen = started;
        }
    });
    adopt(1, cx);
    assert!(
        tabs_of(cx, "t5").is_empty(),
        "the daemon may still share it"
    );
    adopt(60, cx);
    assert_eq!(tabs_of(cx, "t5").len(), 1);
}

#[gpui::test]
fn a_saved_hosts_new_tmux_workspace_waits_for_no_document(cx: &mut TestAppContext) {
    const TMUX: &str = "tmux-0123abcd-0123-4567-89ab-0123456789ab";
    // A new workspace is in no session, so one saved with another gets it too.
    let (view, cx) = remote_window("dev", cx);
    let mut new = listed(TMUX, None);
    new.labels.insert(
        sheprd_session::NEW_WORKSPACE_LABEL.to_owned(),
        "/code/api".to_owned(),
    );
    cx.update(|_, cx| {
        view.update(cx, |view, cx| {
            report(view, new);
            view.adopt_labelled_terminals(true, cx);
        })
    });
    assert_eq!(tabs_of(cx, TMUX).len(), 1);
}

/// A phone's first Herdr 2 chat there comes before any tab here holds one of
/// that core's terminals, so the core is listed without one.
#[cfg(unix)]
#[gpui::test]
fn a_connected_saved_host_is_listed_with_no_tab_of_its_core_here(cx: &mut TestAppContext) {
    let (view, cx) = remote_window("default", cx);
    let dir = tempfile::tempdir().unwrap();
    view.update(cx, |view, _| {
        view.connect_idle_core_for_test(&host(), dir.path());
        assert!(view.core_terminals.tabs.is_empty());
        view.core_terminals
            .poll_infos_for_test(Instant::now(), false);
        assert!(view.core_terminals.infos_of(&host()).unwrap().is_reading());
    });
}
