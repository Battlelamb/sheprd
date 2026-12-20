use super::*;
use crate::machine::broker::ExternalStatus;
use std::path::PathBuf;

#[gpui::test]
fn external_mcp_section_renders_controls_and_copies_stdio_config_immediately(
    cx: &mut TestAppContext,
) {
    let (view, cx) = page(cx, vec![], None);
    view.update(cx, |view, cx| {
        view.machines.external.status = ExternalStatus {
            broker_bin: Some(PathBuf::from(
                "/Applications/Sheprd.app/Contents/MacOS/sheprd-machine-broker",
            )),
            bundled_menubar: Some(PathBuf::from(
                "/Applications/Sheprd.app/Contents/Helpers/SheprdVMMenuBar.app",
            )),
            active_tokens: 2,
            ..ExternalStatus::default()
        };
        cx.notify();
    });
    cx.update(|window, cx| crate::sidebar::layout_tests::full_draw(window, cx).clear(cx));

    for selector in [
        "machine-external-section",
        "machine-external-broker",
        "machine-external-broker-toggle",
        "machine-external-config",
        "machine-external-copy-stdio",
        "machine-external-copy-http",
        "machine-external-tokens",
        "machine-external-token-create",
        "machine-external-token-revoke",
    ] {
        assert!(cx.debug_bounds(selector).is_some(), "{selector}");
    }
    #[cfg(target_os = "macos")]
    {
        assert!(cx.debug_bounds("machine-external-menubar").is_some());
        assert!(cx.debug_bounds("machine-external-menubar-toggle").is_some());
    }

    // Clicking "Copy stdio config" gives immediate feedback on the next frame.
    let copy_btn = cx
        .debug_bounds("machine-external-copy-stdio")
        .unwrap()
        .center();
    cx.simulate_click(copy_btn, Default::default());
    cx.update(|window, cx| crate::sidebar::layout_tests::full_draw(window, cx).clear(cx));
    view.read_with(cx, |view, _| {
        assert!(view.machines.external.status_notice.is_some());
        assert!(view.machines.external.status_error.is_none());
    });
    assert!(cx.debug_bounds("machine-external-notice").is_some());
}

#[gpui::test]
fn broker_toggle_sets_pending_state_synchronously_and_reports_missing_binary_error(
    cx: &mut TestAppContext,
) {
    let (view, cx) = page(cx, vec![], None);
    view.update(cx, |view, cx| {
        view.controls.preference_io =
            Some(crate::settings_window::controls::preferences::PreferenceIo::recording(|_| {}));
        view.machines.external.status = ExternalStatus {
            broker_bin: Some(PathBuf::from("/nonexistent/sheprd-machine-broker")),
            ..ExternalStatus::default()
        };
        // Calling the action handler directly must set pending state synchronously,
        // before any background task executes.
        view.toggle_mcp_broker(true, cx);
        assert!(
            view.machines.external.busy_broker,
            "busy_broker must flip synchronously for <50ms feedback"
        );
        assert!(view.machines.external.status_notice.is_some());
        assert!(view.machines.external.status_error.is_none());
    });

    cx.run_until_parked();
    cx.update(|window, cx| crate::sidebar::layout_tests::full_draw(window, cx).clear(cx));

    // Pending state must clear on completion (and show error when bundled binary is absent).
    view.read_with(cx, |view, _| {
        assert!(!view.machines.external.busy_broker);
        if crate::machine::broker::broker_binary().is_none() {
            assert!(view.machines.external.status_error.is_some());
        }
    });
    if crate::machine::broker::broker_binary().is_none() {
        assert!(cx.debug_bounds("machine-external-error").is_some());
    }
}

#[gpui::test]
fn broker_toggle_does_not_run_when_settings_is_busy_or_save_fails(cx: &mut TestAppContext) {
    let (view, cx) = page(cx, vec![], None);
    // 1. While another Settings save is in flight (`self.busy()`), toggling is ignored.
    view.update(cx, |view, cx| {
        view.saving = true;
        view.toggle_mcp_broker(true, cx);
        assert!(
            !view.machines.external.busy_broker,
            "toggle must not start broker work while Settings is busy saving"
        );
        assert!(view.machines.external.status_notice.is_none());
        view.saving = false;
    });

    // 2. When saving the preference fails, the broker command must NOT run and
    //    `busy_broker` must clear so the toggle never gets stuck.
    view.update(cx, |view, cx| {
        view.controls.preference_io =
            Some(crate::settings_window::controls::preferences::PreferenceIo::failing());
        view.toggle_mcp_broker(true, cx);
        assert!(view.machines.external.busy_broker);
    });
    cx.run_until_parked();
    view.read_with(cx, |view, _| {
        assert!(
            !view.machines.external.busy_broker,
            "busy_broker must clear when preference save fails"
        );
        assert!(
            view.machines.external.status_error.is_none(),
            "broker command must not execute after a failed preference save"
        );
        assert!(
            view.machines.external.status_notice.is_none(),
            "stale pending notice must clear when preference save fails"
        );
    });
}
