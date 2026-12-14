use super::{Watch, Watches, forget_closed, key_input, named};
use crate::browser::{Location, Scope, Store};
use gpui::{Keystroke, Modifiers, TestAppContext};
use sheprd_control_protocol::protocol::tabs::{MachineModifier, TabOp};

fn stroke(text: &'static str) -> Keystroke {
    Keystroke::parse(text).unwrap_or_else(|_| Keystroke {
        modifiers: Modifiers::default(),
        key: text.to_owned(),
        key_char: None,
    })
}

#[test]
fn typed_text_types_and_named_keys_press() {
    let mut typed = stroke("a");
    typed.key_char = Some("a".to_owned());
    assert!(matches!(key_input(&typed), Some(TabOp::MachineType { text, .. }) if text == "a"));
    assert!(matches!(
        key_input(&stroke("enter")),
        Some(TabOp::MachineKey { key, .. }) if key == "return"
    ));
    assert!(matches!(
        key_input(&stroke("ctrl-c")),
        Some(TabOp::MachineKey { key, modifiers, .. })
            if key == "c" && modifiers == [MachineModifier::Control]
    ));
}

#[test]
fn the_apps_own_shortcuts_stay_the_apps() {
    assert!(key_input(&stroke("cmd-w")).is_none());
}

#[test]
fn input_is_aimed_at_the_tabs_machine() {
    let op = named(
        TabOp::MachineType {
            name: String::new(),
            text: "x".to_owned(),
        },
        "default".to_owned(),
    );
    assert!(matches!(op, TabOp::MachineType { name, .. } if name == "default"));
}

/// A tab hidden for a while has no frame loop left to clean up after it.
#[gpui::test]
fn closing_a_tab_whose_loop_stopped_drops_its_watch(cx: &mut TestAppContext) {
    cx.update(|cx| {
        let opened = Store::update(cx, |store| {
            store.open(
                Scope::local(std::path::Path::new("/tmp/sheprd-watch-test.sock")),
                "w0",
                Some(Location::Devices),
                None,
            )
        });
        let Some(id) = opened else {
            panic!("the tab did not open");
        };
        let watch = Watch::new(cx.focus_handle());
        assert!(!watch.running);
        cx.default_global::<Watches>().watches.insert(id, watch);

        forget_closed(cx);
        assert!(cx.global::<Watches>().watches.contains_key(&id));
        Store::update(cx, |store| store.close(id));
        forget_closed(cx);
        assert!(cx.global::<Watches>().watches.is_empty());
    });
}

#[gpui::test]
fn hidden_recording_tab_keeps_stop_and_status_within_its_workspace(cx: &mut TestAppContext) {
    use super::RecordAction;
    use crate::sidebar::layout_tests::{fixture_window, snapshot};

    let (view, cx) = cx.add_window_view(|window, cx| {
        let mut view = fixture_window(window, cx);
        let mut shown = snapshot(40);
        shown.focused_workspace_id = Some("w0".into());
        shown.focused_tab_id = Some("t0".into());
        view.live.snapshot = Some(std::sync::Arc::new(shown));
        view
    });
    cx.update(|_, cx| {
        view.update(cx, |view, cx| {
            let Some((scope, _)) = view.browser_key() else {
                panic!("missing test workspace");
            };
            for workspace in ["w0", "w1"] {
                let Some(id) = Store::update(cx, |store| {
                    store.open(scope.clone(), workspace, Some(Location::Devices), None)
                }) else {
                    panic!("the tab did not open");
                };
                let watch = Watch::new(cx.focus_handle());
                cx.default_global::<Watches>().watches.insert(id, watch);
                assert!(view.tab_recorder(id, RecordAction::Start, cx).is_none());
                for action in [RecordAction::Stop, RecordAction::Status] {
                    assert_eq!(
                        view.tab_recorder(id, action, cx).is_some(),
                        workspace == "w0"
                    );
                }
            }
        });
    });
}
