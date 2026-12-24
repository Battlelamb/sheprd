//! Settings > Fleet warns when this computer's fleet log is full, with
//! a Restart, and says nothing while the log takes changes.
use super::fleet::{FULL, HOSTED, SPLIT, page, serial};
use super::*;
use crate::{
    device_tags::Daemon,
    fleet::{Fleet, Standing},
};
use sheprd_client::ConnectTarget;

#[gpui::test]
fn a_full_fleet_log_shows_a_warning_with_restart(cx: &mut TestAppContext) {
    let _serial = serial();
    let cx = page(cx, true);
    assert!(cx.debug_bounds("fleet-stuck").is_none());

    FULL.store(true, Ordering::SeqCst);
    cx.update(|_, cx| Fleet::refresh(cx));
    cx.run_until_parked();
    remote_control::draw(cx);
    assert!(cx.debug_bounds("fleet-stuck").is_some());
    assert!(cx.debug_bounds("fleet-stuck-restart").is_some());
    FULL.store(false, Ordering::SeqCst);
}

#[gpui::test]
fn a_shared_host_with_a_full_log_shows_the_warning(cx: &mut TestAppContext) {
    let _serial = serial();
    let cx = page(cx, true);
    HOSTED.store(true, Ordering::SeqCst);
    FULL.store(true, Ordering::SeqCst);
    cx.update(|_, cx| Fleet::refresh(cx));
    cx.run_until_parked();
    remote_control::draw(cx);
    assert!(cx.debug_bounds("fleet-hosted").is_some());
    assert!(cx.debug_bounds("fleet-stuck").is_some());
    FULL.store(false, Ordering::SeqCst);
    HOSTED.store(false, Ordering::SeqCst);
}

#[gpui::test]
fn a_split_fleet_shows_the_warning_without_a_restart(cx: &mut TestAppContext) {
    let _serial = serial();
    let cx = page(cx, true);
    SPLIT.store(true, Ordering::SeqCst);
    cx.update(|_, cx| Fleet::refresh(cx));
    cx.run_until_parked();
    remote_control::draw(cx);
    assert!(cx.debug_bounds("fleet-stuck").is_some());
    // Restarting a daemon does not bring two logs together.
    assert!(cx.debug_bounds("fleet-stuck-restart").is_none());
    SPLIT.store(false, Ordering::SeqCst);
}

#[gpui::test]
fn a_member_behind_offers_restart_only_while_the_fleet_is_whole(cx: &mut TestAppContext) {
    let _serial = serial();
    let cx = page(cx, true);
    // (split, the member's log is full, whether a restart helps)
    for (split, full, restart) in [
        (false, false, true),
        (true, false, false),
        (true, true, true),
    ] {
        SPLIT.store(split, Ordering::SeqCst);
        cx.update(|_, cx| Fleet::refresh(cx));
        cx.run_until_parked();
        cx.update(|_, cx| {
            Fleet::set_standing(cx, "laptop", Standing::Member);
            Fleet::set_stuck(cx, "laptop", full);
            let laptop = Daemon::Remote(ConnectTarget::Ssh {
                target: "me@laptop".into(),
                session: "default".into(),
            });
            let window = cx.new(|_| ()).entity_id();
            let reachable = [("laptop".to_owned(), laptop)].into();
            Fleet::reach(cx, window, &reachable, &Default::default());
        });
        cx.run_until_parked();
        remote_control::draw(cx);
        assert!(cx.debug_bounds("fleet-stuck").is_some());
        assert_eq!(
            cx.debug_bounds("fleet-stuck-restart").is_some(),
            restart,
            "split {split}, full {full}"
        );
    }
    SPLIT.store(false, Ordering::SeqCst);
}
