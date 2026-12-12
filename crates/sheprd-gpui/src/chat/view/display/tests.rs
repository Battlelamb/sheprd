use super::{
    DisplayWatch, PENDING_TRIGGER_TTL, hold_trigger, note_trigger, take_trigger, used_device,
};
use crate::chat::Route;
use gpui::TestAppContext;
use sheprd_chat_protocol::{Entry, EntryId, EntryKind, Tool, ToolKind, ToolStatus};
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
