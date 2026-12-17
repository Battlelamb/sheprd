//! A saved host whose spaces hold Herdr 2 tabs joins its core from the
//! start, as a Herdr 1 host connects, so the sidebar shows it online with
//! its load without the user first opening one of its spaces.

use crate::{
    browser::{Location, Scope, Store},
    core_terminals::{Error, Host, Hub, panes::Panes},
    sidebar::layout_tests::fixture_window,
};
use gpui::TestAppContext;
use sheprd_backend::TerminalId;
use sheprd_client::ConnectTarget;

const REMOTE: &str = "ssh:box";

fn scope() -> Scope {
    Scope::endpoint(REMOTE)
}

fn target() -> ConnectTarget {
    ConnectTarget::Ssh {
        target: "box".into(),
        session: "work".into(),
    }
}

fn saved_tab(terminal: &str, cx: &mut gpui::App) {
    Store::update(cx, |store| {
        let panes = Panes::single(TerminalId::new(terminal).unwrap());
        store.open(
            scope(),
            "space-1",
            Some(Location::core_terminal(panes, false)),
            None,
        )
    });
}

#[gpui::test]
fn a_host_with_saved_herdr_2_tabs_joins_its_core_while_another_is_shown(cx: &mut TestAppContext) {
    let (view, cx) = cx.add_window_view(|window, cx| {
        let mut view = fixture_window(window, cx);
        view.endpoints.push(crate::endpoint::Endpoint::new(
            REMOTE.into(),
            "Box".into(),
            target(),
            true,
        ));
        view
    });
    view.update_in(cx, |view, window, cx| {
        // This computer is shown; the host's spaces are only listed.
        assert_eq!(view.selected_endpoint, 0);
        assert!(view.saved_core_hosts(cx).is_empty(), "no saved tab yet");
        // A tmux or sheprd tab there is not herdr-core's.
        saved_tab("tmux-0123abcd-0123-4567-89ab-0123456789ab", cx);
        saved_tab("sheprd-0123abcd-0123-4567-89ab-0123456789ab", cx);
        assert!(
            view.saved_core_hosts(cx).is_empty(),
            "tmux and sheprd tabs need no herdr-core"
        );

        saved_tab("t1", cx);
        assert_eq!(view.saved_core_hosts(cx), vec![Host::Remote(scope())]);
        let host = Host::Remote(scope());
        view.core_terminals.set_remote_hub_for_test(
            scope(),
            target(),
            Hub::with_join(|_| Err(Error::NotRemote)),
        );
        view.poll_core_hubs(window, cx);
        let dials = view.core_terminals.hub_of(&host).unwrap().dials();
        assert_eq!(dials, 1, "joined without its tab being shown");

        // A paused device is not dialled.
        view.endpoints[1].enabled = false;
        assert!(view.saved_core_hosts(cx).is_empty());
    });
}
