//! The Settled Stream draws its agents as the Android app draws its agent
//! rows: the title, the latest reply as a preview, and a footer of
//! worktree · host, the pull request, and the status in words.

use super::Data;
use super::three_pane::slot_texts;
use moonframe::moonframe_core::{Roots, Workspace};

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
        ("recency", 10.0.into()),
    ])
}

fn settled_stream_texts() -> Vec<String> {
    settled_stream_texts_with(false)
}

/// The Settled Stream's texts, its workspace's host hidden by the Hide host
/// setting when `hide_host`.
fn settled_stream_texts_with(hide_host: bool) -> Vec<String> {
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
    let ws = Data::map(fields);
    workspace.set_host(
        "sheprd",
        Data::map([
            ("moonframe_layouts", true.into()),
            ("section", false.into()),
            ("sidebar_visible", true.into()),
            ("multi", true.into()),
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
    slot_texts(&workspace, "settled_agents")
}

#[test]
fn settled_stream_rows_show_preview_place_and_status_like_android() {
    let texts = settled_stream_texts();
    for expected in [
        "Continue all three tracks",
        "All three tracks completed.",
        "v2 moonframe · m4max",
        "#440",
        "Finished 3m ago",
        "Reading the rows",
        "Working · 0:10",
        // Needs you tells no time, so the title keeps it.
        "Needs you",
        "5m",
    ] {
        assert!(
            texts.iter().any(|text| text == expected),
            "missing `{expected}` in {texts:?}"
        );
    }
    // No inline Settle button: settling lives in the right-click menu.
    assert!(!texts.iter().any(|text| text == "Settle ✓"), "{texts:?}");
}

#[test]
fn settled_stream_rows_honor_the_hide_host_setting() {
    let texts = settled_stream_texts_with(true);
    assert!(
        texts.iter().any(|text| text == "v2 moonframe")
            && !texts.iter().any(|text| text == "v2 moonframe · m4max"),
        "the host hidden: {texts:?}"
    );
}
