//! Settings > Fleet warns when this computer's fleet log is full, with
//! a Restart, and says nothing while the log takes changes.
use super::fleet::{FULL, page, serial};
use super::*;
use crate::fleet::Fleet;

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
