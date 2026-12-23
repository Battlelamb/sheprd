use self::activity::Group;
use super::*;

mod automations;
#[allow(clippy::unwrap_used)]
mod merge_now;
mod order;
mod pull_requests;
#[allow(clippy::unwrap_used)]
mod verdict;
use sheprd_chat_protocol::{Activity, ActivityKind, ActivityState, Transcript};

#[core::prelude::v1::test]
fn a_path_is_named_by_its_last_two_parts() {
    assert_eq!(
        short_path("crates/sheprd-gpui/src/chat/view.rs"),
        "chat/view.rs"
    );
    assert_eq!(short_path("view.rs"), "view.rs");
    assert_eq!(short_path("src/view.rs"), "src/view.rs");
    assert_eq!(short_path(r"C:\work\src\view.rs"), r"src\view.rs");
}

#[core::prelude::v1::test]
fn the_rail_needs_a_wide_pane() {
    let pane = |width: f32| Bounds::new(point(px(0.), px(0.)), size(px(width), px(400.)));
    assert!(fits(pane(MIN_PANE)));
    assert!(!fits(pane(MIN_PANE - 1.)));
}

fn activity(call: &str, kind: ActivityKind, state: ActivityState, ended: Option<u64>) -> Activity {
    Activity {
        call_id: call.to_owned(),
        detail: None,
        finished_ms: ended,
        kind,
        label: call.to_owned(),
        started_ms: 1,
        state,
        stoppable: false,
    }
}

fn calls<'a>(list: &[&'a Activity]) -> Vec<&'a str> {
    list.iter()
        .map(|activity| activity.call_id.as_str())
        .collect()
}

#[core::prelude::v1::test]
fn a_section_lists_what_runs_in_order_then_what_ended_latest_first() {
    let transcript = Transcript {
        activities: vec![
            activity("old", ActivityKind::Shell, ActivityState::Finished, Some(5)),
            activity("first", ActivityKind::Shell, ActivityState::Running, None),
            activity("new", ActivityKind::Shell, ActivityState::Killed, Some(9)),
            activity("second", ActivityKind::Shell, ActivityState::Running, None),
            activity(
                "agent",
                ActivityKind::Subagent,
                ActivityState::Running,
                None,
            ),
        ],
        ..Transcript::default()
    };
    let shells = Group::of(&transcript, RailSection::Shells);
    assert_eq!(calls(&shells.running), ["first", "second"]);
    assert_eq!(calls(&shells.ended), ["new", "old"]);
    assert_eq!(
        calls(&Group::of(&transcript, RailSection::Subagents).running),
        ["agent"]
    );
}

#[core::prelude::v1::test]
fn a_kind_from_a_newer_program_is_still_listed() {
    let transcript = Transcript {
        activities: vec![activity(
            "new",
            ActivityKind::Other,
            ActivityState::Running,
            None,
        )],
        ..Transcript::default()
    };
    assert!(!Group::of(&transcript, RailSection::Tasks).is_empty());
    assert!(Group::of(&transcript, RailSection::Subagents).is_empty());
}

#[core::prelude::v1::test]
fn monitors_have_a_section_of_their_own() {
    let transcript = Transcript {
        activities: vec![activity(
            "watch",
            ActivityKind::Monitor,
            ActivityState::Running,
            None,
        )],
        ..Transcript::default()
    };
    assert!(!Group::of(&transcript, RailSection::Monitors).is_empty());
    assert!(Group::of(&transcript, RailSection::Shells).is_empty());
}

#[core::prelude::v1::test]
fn a_shell_that_waits_says_what_for_unless_it_says_more() {
    let empty = Transcript::default();
    let detail = |kind, label: &str, detail: Option<&str>| {
        let mut shell = activity(label, kind, ActivityState::Running, None);
        shell.detail = detail.map(str::to_owned);
        activity::running_detail(&shell, &empty)
            .map(|text| text.replace(['\u{2068}', '\u{2069}'], ""))
    };
    let wait = "while true; do sleep 30; gh run view 77; done";
    assert_eq!(
        detail(ActivityKind::Shell, wait, None).as_deref(),
        Some("Waiting for CI run 77")
    );
    assert_eq!(
        detail(ActivityKind::Shell, wait, Some("step 3")).as_deref(),
        Some("step 3")
    );
    assert_eq!(detail(ActivityKind::Subagent, wait, None), None);
    assert_eq!(detail(ActivityKind::Shell, "npm run dev", None), None);

    // A multiline background shell's label keeps only its first line; the
    // full command lives on its tool card in the transcript.
    let whole = "export GH_TOKEN=x\nfor i in $(seq 1 5); do sleep 60; gh pr checks 1827; done";
    let mut shell = activity("call-1", ActivityKind::Shell, ActivityState::Running, None);
    shell.label = "export GH_TOKEN=x".into();
    let transcript = Transcript {
        entries: vec![sheprd_chat_protocol::Entry {
            id: sheprd_chat_protocol::EntryId(1),
            kind: sheprd_chat_protocol::EntryKind::Tool(sheprd_chat_protocol::Tool {
                call_id: "call-1".into(),
                content: vec![sheprd_chat_protocol::ToolContent::Text { text: whole.into() }],
                kind: sheprd_chat_protocol::ToolKind::Execute,
                locations: Vec::new(),
                parent: None,
                started_ms: None,
                status: sheprd_chat_protocol::ToolStatus::InProgress,
                title: "`export GH_TOKEN=x` (+1 more line)".into(),
            }),
        }],
        ..Transcript::default()
    };
    assert_eq!(
        activity::running_detail(&shell, &transcript)
            .map(|text| text.replace(['\u{2068}', '\u{2069}'], ""))
            .as_deref(),
        Some("Waiting for CI checks on #1827")
    );
}
