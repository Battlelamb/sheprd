//! The Settled Stream draws its agents as the phone apps draw their agent
//! rows: the title, the latest reply as a preview, and a line of
//! project › space · host · status with the pull request. Text buttons
//! rotate its order and the host grouping, and its composer opens the New
//! worktree window filled in.

use super::Data;
use super::three_pane::slot_texts;
use crate::luau_window::{Action, action};
use moonframe::moonframe_core::{Node, Part, Roots, Stack, TransitionKind, Workspace};

fn agent(pane: &str, title: &str, status: &str, preview: &str, time: &str) -> Data {
    Data::map([
        ("pane", pane.into()),
        ("endpoint", "ssh:m4max".into()),
        ("host", "m4max".into()),
        ("workspace", "w-moon".into()),
        ("project_id", "repo:sheprd".into()),
        ("project_name", "sheprd".into()),
        ("name", "claude".into()),
        ("title", title.into()),
        ("status", status.into()),
        ("preview", preview.into()),
        ("time_label", time.into()),
        ("unread", true.into()),
        // A working agent is the newest, so Recent and Priority differ.
        (
            "recency",
            if status == "working" { 20.0 } else { 10.0 }.into(),
        ),
    ])
}

fn settled_stream_texts() -> Vec<String> {
    settled_stream_texts_with(false)
}

/// The Settled Stream's texts, its workspace's host hidden by the Hide host
/// setting when `hide_host`.
fn settled_stream_texts_with(hide_host: bool) -> Vec<String> {
    slot_texts(&settled_stream(hide_host), "settled_agents")
}

/// The Settled Stream over three agents of one linked worktree on m4max.
fn settled_stream(hide_host: bool) -> Workspace {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("moonframe/app");
    let mut workspace = Workspace::open(Roots::new([root]), true);
    let mut fields = vec![
        ("id", "w-moon".into()),
        ("endpoint", "ssh:m4max".into()),
        ("host", "m4max".into()),
        ("project_id", "repo:sheprd".into()),
        ("project_name", "sheprd".into()),
        ("repo", "sheprd".into()),
        ("label", "v2 moonframe".into()),
        ("branch", "worktree/misty-meadow-227a".into()),
        ("linked", true.into()),
        ("pr", "#440".into()),
    ];
    if hide_host {
        fields.push(("show_host", false.into()));
    }
    // The host lists the same checkout again, without the merged list's
    // project id, as a device's own rows do.
    let own = fields
        .iter()
        .filter(|(key, _)| *key != "project_id")
        .cloned()
        .collect::<Vec<_>>();
    let ws = Data::map(fields);
    workspace.set_host(
        "sheprd",
        Data::map([
            ("moonframe_layouts", true.into()),
            ("section", false.into()),
            ("sidebar_visible", true.into()),
            ("multi", true.into()),
            (
                "devices",
                Data::List(vec![Data::map([
                    ("id", "ssh:m4max".into()),
                    ("label", "m4max".into()),
                    ("workspaces", Data::List(vec![Data::map(own)])),
                ])]),
            ),
            ("workspaces", Data::List(vec![ws])),
            (
                "agents",
                Data::List(vec![
                    agent(
                        "p1",
                        "Continue all three tracks",
                        "done",
                        "All three tracks completed.",
                        "3m",
                    ),
                    agent(
                        "p2",
                        "Look at the Android listing",
                        "working",
                        "Reading the rows",
                        "0:10",
                    ),
                    agent("p3", "Approve the push", "blocked", "May I push?", "5m"),
                ]),
            ),
        ]),
    );
    workspace.send(
        "shell",
        "shell",
        Data::map([("set_window_layout", "settled_stream".into())]),
    );
    workspace.flush();
    workspace
}

#[test]
fn settled_stream_rows_show_preview_place_and_status_like_the_phones() {
    let texts = settled_stream_texts();
    for expected in [
        "Continue all three tracks",
        "All three tracks completed.",
        // project › space · host and the pull request, then the status.
        "sheprd",
        "›",
        "v2 moonframe",
        "· m4max",
        "Done",
        "#440",
        "3m",
        "Reading the rows",
        "Working",
        "0:10",
        "Needs you",
        "May I push?",
        "5m",
    ] {
        assert!(
            texts.iter().any(|text| text == expected),
            "missing `{expected}` in {texts:?}"
        );
    }
    // No inline Settle button: settling lives in the right-click menu.
    assert!(!texts.iter().any(|text| text == "Settle ✓"), "{texts:?}");
    // The phone's order by default: who needs you, then done, then working.
    let at = |title: &str| texts.iter().position(|text| text == title);
    assert!(
        at("Approve the push") < at("Continue all three tracks")
            && at("Continue all three tracks") < at("Look at the Android listing"),
        "{texts:?}"
    );
}

/// The stacks of `class` in `node`, top to bottom.
fn stacks<'a>(node: &'a Node, class: &str, found: &mut Vec<&'a Stack>) {
    let children = match node {
        Node::Stack(stack) => {
            if stack.look.class.iter().any(|name| name == class) {
                found.push(stack);
            }
            &stack.children
        }
        Node::Popover(popover) => &popover.anchor,
        Node::List(list) => &list.rows,
        _ => return,
    };
    for child in children {
        stacks(child, class, found);
    }
}

/// The parts of the Settled Stream drawn with `class`.
fn parts<'a>(workspace: &'a Workspace, class: &str) -> Vec<&'a Stack> {
    let view = workspace
        .slot("settled_agents")
        .and_then(|slot| slot.view())
        .unwrap_or_else(|| panic!("missing the Settled Stream's view"));
    let mut found = Vec::new();
    stacks(view, class, &mut found);
    found
}

#[test]
fn the_status_ends_the_row_with_the_phone_s_mark() {
    let workspace = settled_stream(false);
    let marks = parts(&workspace, "mf-stream-status")
        .iter()
        .map(|status| match status.children.as_slice() {
            [Node::Icon(icon), Node::Text(_)] => Some((icon.name.name(), icon.spin)),
            [Node::Stack(_), Node::Text(_)] => None,
            other => panic!("a mark, then the word: {other:?}"),
        })
        .collect::<Vec<_>>();
    // Needs you and done have a dot; the working agent the turning orbit.
    assert_eq!(marks, [None, None, Some(("app-status-orbit", true))]);
}

#[test]
fn rows_keep_their_key_as_the_order_changes_so_they_can_move() {
    let mut workspace = settled_stream(false);
    let keys = |workspace: &Workspace| {
        parts(workspace, "mf-stream-item")
            .iter()
            .filter_map(|row| row.key.clone())
            .filter(|key| key.starts_with("ag2"))
            .collect::<Vec<_>>()
    };
    let before = keys(&workspace);
    assert_eq!(before.len(), 3);
    workspace.send(
        "settled_agents",
        "settled_agents",
        Data::map([("cycle_sort", true.into())]),
    );
    workspace.flush();
    let mut after = keys(&workspace);
    assert_ne!(before, after, "Recent has another order");
    let mut sorted = before;
    sorted.sort();
    after.sort();
    assert_eq!(sorted, after);
}

/// The rows a `ui.list` under `node` holds itself.
fn list_rows<'a>(node: &'a Node, found: &mut Vec<&'a Node>) {
    match node {
        Node::List(list) => found.extend(&list.rows),
        Node::Stack(stack) => {
            for child in &stack.children {
                list_rows(child, found);
            }
        }
        _ => {}
    }
}

/// Moonframe eases a list's own row to a new place only when it has a key
/// and its rules, resolved as here, give it a transition that takes time.
/// Its tests cover the motion (`e2e/list_leaving.rs`, `render/list/moving`);
/// this one, that the app's stylesheet asks for it.
#[test]
fn every_settled_stream_row_has_a_transition_to_move_with() {
    let workspace = settled_stream(false);
    let slot = workspace
        .slot("settled_agents")
        .unwrap_or_else(|| panic!("missing the settled_agents slot"));
    let view = slot
        .view()
        .unwrap_or_else(|| panic!("missing the Settled Stream's view"));
    let mut rows = Vec::new();
    list_rows(view, &mut rows);
    // Three agents under their headings, and the Settled heading.
    assert!(rows.len() > 3, "{} rows", rows.len());
    for row in rows {
        let Node::Stack(stack) = row else {
            panic!("a row that cannot move: {row:?}");
        };
        assert!(stack.key.is_some(), "a row without a key: {stack:?}");
        let transition = workspace
            .stylesheet()
            .resolve(Part::Column, &stack.look, false, slot.rules())
            .base
            .transition
            .unwrap_or_else(|| panic!("{:?} has no transition", stack.key));
        assert_ne!(transition.kind, TransitionKind::None, "{:?}", stack.key);
        assert_eq!(
            transition.duration,
            std::time::Duration::from_millis(260),
            "{:?}",
            stack.key
        );
    }
}

#[test]
fn settled_stream_rows_honor_the_hide_host_setting() {
    let texts = settled_stream_texts_with(true);
    assert!(
        texts.iter().any(|text| text == "v2 moonframe")
            && !texts.iter().any(|text| text == "· m4max"),
        "the host hidden: {texts:?}"
    );
}

#[test]
fn the_sort_button_rotates_priority_recent_and_project() {
    let mut workspace = settled_stream(false);
    let mut seen = Vec::new();
    for _ in 0..4 {
        let texts = slot_texts(&workspace, "settled_agents");
        let label = ["Priority", "Recent", "Project"]
            .into_iter()
            .find(|label| texts.iter().any(|text| text == label));
        seen.push(label);
        workspace.send(
            "settled_agents",
            "settled_agents",
            Data::map([("cycle_sort", true.into())]),
        );
        workspace.flush();
    }
    assert_eq!(
        seen,
        [
            Some("Priority"),
            Some("Recent"),
            Some("Project"),
            Some("Priority")
        ]
    );
}

#[test]
fn the_host_button_shows_the_merge_hosts_mode_and_sets_the_next() {
    let workspace = settled_stream(false);
    let texts = slot_texts(&workspace, "settled_agents");
    assert!(texts.iter().any(|text| text == "Merged"), "{texts:?}");
    // The button sends the next mode to the window, which keeps the setting.
    assert_eq!(
        action(&Data::map([("set_merge_hosts", "hide_host".into())])),
        Some(Action::SetMergeHosts(crate::config::MergeHosts::HideHost))
    );
}

#[test]
fn the_composer_opens_new_worktree_for_the_project_with_the_prompt_and_host() {
    let mut workspace = settled_stream(false);
    let texts = slot_texts(&workspace, "settled_agents");
    assert!(
        texts.iter().any(|text| text == "sheprd") && texts.iter().any(|text| text == "m4max"),
        "the composer's project and host chips: {texts:?}"
    );
    workspace.take_outbox();
    for message in [
        Data::map([
            ("prompt_edit", true.into()),
            ("value", "Fix the rail".into()),
        ]),
        Data::map([(
            "start_new",
            Data::map([
                ("workspace", "w-moon".into()),
                ("endpoint", "ssh:m4max".into()),
                ("host", "ssh:m4max".into()),
            ]),
        )]),
    ] {
        workspace.send("settled_agents", "settled_agents", message);
        workspace.flush();
    }
    let asked = workspace
        .take_outbox()
        .into_iter()
        .filter_map(|(_, _, message)| action(&message))
        .collect::<Vec<_>>();
    assert_eq!(
        asked,
        [Action::NewWorktreeFor {
            endpoint: Some("ssh:m4max".into()),
            workspace: "w-moon".into(),
            host: Some("ssh:m4max".into()),
            prompt: "Fix the rail".into(),
        }]
    );
    // Sent, the prompt clears.
    let texts = slot_texts(&workspace, "settled_agents");
    assert!(
        !texts.iter().any(|text| text == "Fix the rail"),
        "{texts:?}"
    );
}

#[test]
fn the_composer_lists_a_checkout_once_whichever_list_names_it() {
    let mut workspace = settled_stream(false);
    let count = |workspace: &Workspace| {
        slot_texts(workspace, "settled_agents")
            .iter()
            .filter(|text| *text == "sheprd")
            .count()
    };
    let closed = count(&workspace);
    workspace.send(
        "settled_agents",
        "settled_agents",
        Data::map([("composer_menu", "project".into())]),
    );
    workspace.flush();
    // One project, so its chip opens no menu and adds no row.
    assert_eq!(count(&workspace), closed);
}

#[test]
fn sending_while_a_draft_is_open_keeps_the_prompt() {
    let mut workspace = settled_stream(false);
    let start = |keep: bool| {
        Data::map([(
            "start_new",
            Data::map([
                ("workspace", "w-moon".into()),
                ("endpoint", "ssh:m4max".into()),
                ("keep", keep.into()),
            ]),
        )])
    };
    workspace.take_outbox();
    for message in [
        Data::map([
            ("prompt_edit", true.into()),
            ("value", "Fix the rail".into()),
        ]),
        // Refused by the app while a draft is open, so the text stays.
        start(true),
        start(false),
        // Sent, it clears.
        start(false),
    ] {
        workspace.send("settled_agents", "settled_agents", message);
        workspace.flush();
    }
    let prompts = workspace
        .take_outbox()
        .into_iter()
        .filter_map(|(_, _, message)| match action(&message) {
            Some(Action::NewWorktreeFor { prompt, .. }) => Some(prompt),
            _ => None,
        })
        .collect::<Vec<_>>();
    assert_eq!(prompts, ["Fix the rail", "Fix the rail", ""]);
}
