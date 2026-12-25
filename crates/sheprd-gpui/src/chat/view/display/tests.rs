use super::{
    ChatDisplayWatches, DisplayWatch, PENDING_TRIGGER_TTL, auto_target_matches, device_action,
    hold_trigger, note_trigger, take_trigger, update_trigger, used_device,
};
use crate::{chat::Route, config::chat::DeviceView};
use gpui::TestAppContext;
use sheprd_chat_protocol::{Entry, EntryId, EntryKind, Tool, ToolKind, ToolStatus, Transcript};
use std::time::Instant;

fn call(id: u64, title: &str) -> Entry {
    Entry {
        id: EntryId(id),
        kind: EntryKind::Tool(Tool {
            call_id: format!("call-{id}"),
            content: Vec::new(),
            kind: ToolKind::Execute,
            locations: Vec::new(),
            parent: None,
            started_ms: None,
            status: ToolStatus::default(),
            title: title.to_owned(),
        }),
    }
}

#[gpui::test]
fn device_view_button_off_and_auto_handle_new_calls(cx: &mut TestAppContext) {
    cx.update(|cx| {
        for mode in [DeviceView::default(), DeviceView::Off, DeviceView::Auto] {
            let pane = mode.name();
            update_trigger(pane, mode, true, None, cx);
            for (id, command) in [(1, "adb devices"), (2, "flutter run")] {
                let mut transcript = Transcript::new("agent");
                transcript.entries.push(call(id, command));
                let latest = device_action(mode, &transcript).map(|action| action.entry_seq);
                assert_eq!(latest, (mode != DeviceView::Off).then_some(id));
                update_trigger(pane, mode, true, latest, cx);
                assert_eq!(take_trigger(pane, true, cx), mode == DeviceView::Auto);
            }
        }
    });
}

#[test]
fn device_view_auto_never_substitutes_a_different_phone_or_desktop() -> anyhow::Result<()> {
    use crate::display::{actions::parse_command_text, live::resolve_explicit_descriptor};
    use anyhow::Context;
    let device = |id| resolve_explicit_descriptor(&Route::Local, id, &[], false);
    let one = device("android:one");
    let two = device("android:two");
    let host = resolve_explicit_descriptor(&Route::Ssh("remote".into()), "host", &[], false);
    let both = [one.clone(), two.clone()];
    let named = parse_command_text(1, "adb -s one shell input tap 1 2").context("named device")?;
    let unnamed = parse_command_text(2, "adb shell input tap 1 2").context("unnamed device")?;
    assert!(auto_target_matches(&named, &one, &both));
    assert!(!auto_target_matches(
        &named,
        &two,
        std::slice::from_ref(&two)
    ));
    assert!(!auto_target_matches(&unnamed, &one, &both));
    assert!(auto_target_matches(
        &unnamed,
        &one,
        std::slice::from_ref(&one)
    ));
    assert!(!auto_target_matches(
        &unnamed,
        &host,
        std::slice::from_ref(&host)
    ));
    Ok(())
}

#[gpui::test]
fn device_view_reload_resets_hidden_chats_without_closing_manual_views(cx: &mut TestAppContext) {
    let (view, cx) = cx.add_window_view(crate::sidebar::layout_tests::fixture_window);
    for disabled in [DeviceView::Button, DeviceView::Off] {
        view.update(cx, |view, cx| {
            view.config.chat.device_view = DeviceView::Auto;
            for (pane, explicit) in [("automatic", false), ("manual", true)] {
                let mut watch = DisplayWatch::new(Route::Local, "android:one".into(), explicit);
                watch.open = true;
                cx.default_global::<ChatDisplayWatches>()
                    .watches
                    .insert(pane.into(), watch);
            }
            update_trigger("pending", DeviceView::Auto, true, None, cx);
            update_trigger("pending", DeviceView::Auto, true, Some(1), cx);
            update_trigger("hidden", DeviceView::Auto, true, Some(1), cx);
        });
        // No chat renders between the two successful reloads.
        for mode in [disabled, DeviceView::Auto] {
            view.update(cx, |view, cx| {
                view.load_gui_config_with(
                    move || {
                        let mut config = crate::config::Config::default();
                        config.chat.device_view = mode;
                        Ok((config, Default::default()))
                    },
                    cx,
                );
            });
            cx.run_until_parked();
            view.update(cx, |view, cx| {
                assert_eq!(view.config.chat.device_view, mode);
                assert!(!take_trigger("pending", true, cx));
                let displays = cx.default_global::<ChatDisplayWatches>();
                assert!(!displays.watches["automatic"].open);
                assert!(displays.watches["manual"].open);
            });
        }
        view.update(cx, |_, cx| {
            update_trigger("hidden", DeviceView::Auto, true, Some(2), cx);
            assert!(!take_trigger("hidden", true, cx));
            update_trigger("hidden", DeviceView::Auto, true, Some(3), cx);
            assert!(take_trigger("hidden", true, cx));
        });
    }
}

#[gpui::test]
fn only_a_call_made_after_the_chat_loaded_opens_the_viewer(cx: &mut TestAppContext) {
    cx.update(|cx| {
        // Nothing counts before the history arrives.
        assert_eq!(note_trigger("a", false, Some(4), cx), None);
        // The history's own calls set the baseline without opening.
        assert_eq!(note_trigger("a", true, Some(4), cx), None);
        assert_eq!(note_trigger("a", true, Some(4), cx), None);
        assert_eq!(note_trigger("a", true, Some(9), cx), Some(9));
        assert_eq!(note_trigger("a", true, Some(9), cx), None);
    });
}

#[gpui::test]
fn each_chat_counts_only_its_own_calls(cx: &mut TestAppContext) {
    cx.update(|cx| {
        assert_eq!(note_trigger("used", true, None, cx), None);
        assert_eq!(note_trigger("other", true, None, cx), None);
        assert_eq!(note_trigger("used", true, Some(3), cx), Some(3));
        // The other chat never ran a device command.
        assert_eq!(note_trigger("other", true, None, cx), None);
    });
}

#[gpui::test]
fn a_conversation_that_starts_over_waits_for_its_next_call(cx: &mut TestAppContext) {
    cx.update(|cx| {
        assert_eq!(note_trigger("a", true, Some(40), cx), None);
        assert_eq!(note_trigger("a", true, Some(2), cx), None);
        assert_eq!(note_trigger("a", true, Some(5), cx), Some(5));
    });
}

#[gpui::test]
fn a_device_call_far_back_in_the_history_still_counts(cx: &mut TestAppContext) {
    let mut entries = vec![call(1, "adb shell input tap 10 20")];
    entries.extend((2..200).map(|id| call(id, "cargo test")));
    cx.update(|cx| {
        assert!(used_device("old", &entries, cx));
        // Later entries are searched on their own and keep the answer.
        entries.push(call(200, "git status"));
        assert!(used_device("old", &entries, cx));
    });
}

#[gpui::test]
fn a_chat_without_device_calls_is_not_counted(cx: &mut TestAppContext) {
    let mut entries: Vec<Entry> = (1..5).map(|id| call(id, "cargo build")).collect();
    cx.update(|cx| {
        assert!(!used_device("plain", &entries, cx));
        entries.push(call(5, "./gradlew installDebug"));
        assert!(used_device("plain", &entries, cx));
    });
}

#[gpui::test]
fn earlier_history_loaded_above_is_searched_too(cx: &mut TestAppContext) {
    let recent: Vec<Entry> = (50..60).map(|id| call(id, "cargo build")).collect();
    cx.update(|cx| {
        assert!(!used_device("paged", &recent, cx));
        let mut full = vec![call(3, "adb install app.apk")];
        full.extend(recent);
        assert!(used_device("paged", &full, cx));
    });
}

#[gpui::test]
fn a_call_waits_for_discovery_to_find_its_display(cx: &mut TestAppContext) {
    cx.update(|cx| {
        hold_trigger("first", Instant::now(), cx);
        // Discovery has not found the device yet: the call stays held.
        assert!(!take_trigger("first", false, cx));
        assert!(!take_trigger("first", false, cx));
        assert!(take_trigger("first", true, cx));
        // It opens the viewer once.
        assert!(!take_trigger("first", true, cx));
    });
}

#[gpui::test]
fn a_call_held_too_long_opens_nothing(cx: &mut TestAppContext) {
    cx.update(|cx| {
        let Some(long_ago) = Instant::now().checked_sub(PENDING_TRIGGER_TTL * 2) else {
            return;
        };
        hold_trigger("stale", long_ago, cx);
        assert!(!take_trigger("stale", true, cx));
    });
}

#[test]
fn a_viewer_the_person_closed_stays_closed_on_another_device() {
    let mut watch = DisplayWatch::new(Route::Local, "android:one".into(), false);
    watch.dismissed = true;
    assert!(
        watch
            .switch_target(Route::Local, "android:two".into(), false)
            .is_none()
    );
    assert_eq!(watch.target_id, "android:two");
    assert!(watch.dismissed);
}
