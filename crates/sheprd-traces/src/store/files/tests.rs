#![allow(clippy::unwrap_used)]

use super::*;
use crate::{
    Host,
    model::{Event, EventKind},
    parse::Parser,
    store::{Cursor, Update},
};
use sheprd_client::herdr::AgentKind;

fn host(id: &str) -> Host {
    Host {
        id: id.into(),
        label: "mac".into(),
        os: "macos".into(),
        user: "dev".into(),
    }
}

struct Seed<'a> {
    host: &'a Host,
    agent: AgentKind,
    id: &'a str,
    cwd: &'a str,
    title: &'a str,
    updated_at: i64,
    events: &'a [Event],
}

fn seed_session(store: &mut Store, seed: Seed<'_>) {
    store.host(seed.host, "local", seed.updated_at).unwrap();
    let mut parser = Parser::new();
    parser.meta.native_id = Some(seed.id.into());
    parser.meta.cwd = Some(seed.cwd.into());
    parser.meta.title = Some(seed.title.into());
    parser.meta.branch = Some("feat/shared".into());
    parser.meta.started_at = Some(seed.updated_at - 60_000);
    parser.meta.updated_at = Some(seed.updated_at);
    let cursor = Cursor {
        session_id: format!("{}:{}", seed.host.id, seed.id),
        ident: format!("ident-{}", seed.id),
        offset: 1,
        parser,
        counted: true,
    };
    store
        .apply(&Update {
            host: seed.host,
            agent: seed.agent,
            path: &format!("/sessions/{}.jsonl", seed.id),
            cursor: &cursor,
            events: seed.events,
            usage: &[],
            restart: false,
        })
        .unwrap();
}

#[test]
fn extracts_paths_from_json_truncated_json_and_apply_patch() {
    assert_eq!(
        extract_edited_paths("Edit", r#"{"file_path":"src/lib.rs","old_string":"a"}"#),
        vec!["src/lib.rs"]
    );
    assert_eq!(
        extract_edited_paths(
            "Write",
            r#"{"file_path":"/repo/src/big.rs","content":"very long truncated payload..."#
        ),
        vec!["/repo/src/big.rs"]
    );
    assert_eq!(
        extract_edited_paths(
            "MultiEdit",
            r#"{"edits":[{"file_path":"a.rs"},{"path":"b.rs"},{"file_path":"a.rs"}]}"#
        ),
        vec!["a.rs", "b.rs"]
    );
    assert_eq!(
        extract_edited_paths(
            "apply_patch",
            "*** Begin Patch\n*** Update File: src/a.rs\n@@\n-x\n+y\n*** Add File: src/b.rs\n*** End Patch"
        ),
        vec!["src/a.rs", "src/b.rs"]
    );
    // Read-only tools are ignored.
    assert!(extract_edited_paths("Read", r#"{"file_path":"src/lib.rs"}"#).is_empty());
}

#[test]
fn attributes_worktree_edits_across_sessions_and_filters_by_path() {
    let mut store = Store::in_memory().unwrap();
    let local = host("h1");
    let now = 1_700_000_000_000;

    seed_session(
        &mut store,
        Seed {
            host: &local,
            agent: AgentKind::Claude,
            id: "s1",
            cwd: "/work/repo",
            title: "Fix review feedback",
            updated_at: now - 120_000,
            events: &[
                Event {
                    seq: 1,
                    at: Some(now - 180_000),
                    kind: EventKind::ToolCall,
                    tool: Some("Edit".into()),
                    text: r#"{"file_path":"/work/repo/src/auth.rs"}"#.into(),
                },
                Event {
                    seq: 2,
                    at: Some(now - 120_000),
                    kind: EventKind::ToolCall,
                    tool: Some("Write".into()),
                    text: r#"{"file_path":"src/auth.rs","content":"truncated..."#.into(),
                },
            ],
        },
    );
    seed_session(
        &mut store,
        Seed {
            host: &local,
            agent: AgentKind::Codex,
            id: "s2",
            cwd: "/work/repo/crates/app",
            title: "Add screenshots",
            updated_at: now - 60_000,
            events: &[Event {
                seq: 1,
                at: Some(now - 60_000),
                kind: EventKind::ToolCall,
                tool: Some("apply_patch".into()),
                text: "*** Begin Patch\n*** Update File: src/ui.rs\n*** End Patch".into(),
            }],
        },
    );
    // Unrelated worktree must not appear.
    seed_session(
        &mut store,
        Seed {
            host: &local,
            agent: AgentKind::Pi,
            id: "s3",
            cwd: "/work/repo-other",
            title: "Other worktree",
            updated_at: now - 30_000,
            events: &[Event {
                seq: 1,
                at: Some(now - 30_000),
                kind: EventKind::ToolCall,
                tool: Some("edit".into()),
                text: r#"{"path":"src/auth.rs"}"#.into(),
            }],
        },
    );

    let all = store
        .file_activity(&FileActivityQuery {
            host_id: Some("h1"),
            root: "/work/repo",
            paths: &[],
            since: now - 3_600_000,
            now,
            limit: 10,
        })
        .unwrap();
    assert_eq!(all.len(), 2);
    assert_eq!(all[0].session.native_id, "s2");
    assert!(all[0].active);
    assert_eq!(all[0].files.len(), 1);
    assert_eq!(all[0].files[0].path, "crates/app/src/ui.rs");
    assert_eq!(all[0].files[0].edits, 1);

    assert_eq!(all[1].session.native_id, "s1");
    assert_eq!(all[1].files.len(), 1);
    assert_eq!(all[1].files[0].path, "src/auth.rs");
    assert_eq!(all[1].files[0].edits, 2);
    assert_eq!(all[1].files[0].tool, "Write");

    // Filtering by a specific file returns only the session that edited it.
    let filtered = store
        .file_activity(&FileActivityQuery {
            host_id: Some("h1"),
            root: "/work/repo",
            paths: &["src/auth.rs".to_owned()],
            since: now - 3_600_000,
            now,
            limit: 10,
        })
        .unwrap();
    assert_eq!(filtered.len(), 1);
    assert_eq!(filtered[0].session.native_id, "s1");

    // Directory prefix filtering matches nested files without false prefix matches.
    let dir_filtered = store
        .file_activity(&FileActivityQuery {
            host_id: Some("h1"),
            root: "/work/repo",
            paths: &["crates/app".to_owned()],
            since: now - 3_600_000,
            now,
            limit: 10,
        })
        .unwrap();
    assert_eq!(dir_filtered.len(), 1);
    assert_eq!(dir_filtered[0].session.native_id, "s2");
}
