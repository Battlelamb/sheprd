//! Settings > Remote control > Relays > Share with your computers: how far
//! sharing the relays and their listen tokens got, and Share now offering
//! them to every machine again.
use super::remote_control::{click, draw, page};
use super::*;
use crate::{
    relay_sharing::{FleetHosts, Progress, RelaySharing},
    settings_window::pages::remote_control::share_line,
};
use sheprd_client::ConnectTarget;

fn plain(line: String) -> String {
    line.replace(['\u{2068}', '\u{2069}'], "")
}

#[test]
fn the_row_says_how_far_sharing_got() {
    let line = |machines, took, running| {
        plain(share_line(Progress {
            machines,
            took,
            running,
        }))
    };
    assert!(line(0, 0, 0).contains("None to share with yet"));
    assert!(line(3, 1, 2).starts_with("Sharing with 2 of 3 computers"));
    assert!(line(1, 1, 0).starts_with("1 of 1 computer listens"));
    assert!(line(3, 2, 0).starts_with("2 of 3 computers listen"));
}

#[gpui::test]
fn share_now_offers_every_fleet_host_again(cx: &mut TestAppContext) {
    let (view, cx, _) = page(cx);
    cx.update(|_, cx| {
        cx.set_global(RelaySharing::default());
        // The settings are not read in this test, so nothing is sent.
        RelaySharing::fleet(
            cx,
            FleetHosts::of(
                "f",
                [(
                    "ssh:home".to_owned(),
                    Some(ConnectTarget::Ssh {
                        target: "penso@r-0123456789abcdef.sheprd.invalid".into(),
                        session: "default".into(),
                    }),
                )],
            ),
        );
    });
    view.update(cx, |view, cx| {
        view.config.remote.relays = Some(vec!["https://relay.example.org".into()]);
        cx.notify();
    });
    draw(cx);
    assert!(cx.debug_bounds("remote-relay-share").is_some());
    assert!(!cx.update(|_, cx| RelaySharing::resending(cx, "ssh:home")));
    click(cx, "remote-relay-share-button");
    assert!(cx.update(|_, cx| RelaySharing::resending(cx, "ssh:home")));
}

#[gpui::test]
fn a_computer_that_left_with_a_token_is_named_until_dismissed(cx: &mut TestAppContext) {
    let (view, cx, _) = page(cx);
    cx.update(|_, cx| {
        cx.set_global(RelaySharing::default());
        RelaySharing::mark_departed(cx, "studio");
    });
    view.update(cx, |view, cx| {
        view.config.remote.relays = Some(vec!["https://relay.example.org".into()]);
        cx.notify();
    });
    draw(cx);
    assert!(cx.debug_bounds("remote-relay-departed").is_some());
    click(cx, "remote-relay-departed-dismiss");
    assert!(cx.debug_bounds("remote-relay-departed").is_none());
    assert!(cx.update(|_, cx| RelaySharing::departed(cx).is_empty()));
}
