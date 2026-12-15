#![allow(clippy::unwrap_used)]

use super::*;
use crate::{
    Host,
    model::{Event, EventKind},
    parse::Parser,
    redact::Redactor,
    store::{Cursor, Update},
};
use serde_json::json;
use sheprd_client::herdr::AgentKind;
use std::path::Path;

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
            home: None,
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
            home: None,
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
            home: None,
            paths: &["crates/app".to_owned()],
            since: now - 3_600_000,
            now,
            limit: 10,
        })
        .unwrap();
    assert_eq!(dir_filtered.len(), 1);
    assert_eq!(dir_filtered[0].session.native_id, "s2");
}

#[test]
fn real_parser_preserves_home_redacted_and_large_write_paths_and_skips_failed_edits() {
    let mut store = Store::in_memory().unwrap();
    let local = host("h1");
    let redactor = Redactor::new(Some(Path::new("/home/me")));
    let big_body = "x".repeat(6000);

    // Claude session:
    // 1. Large Write (> 4 KiB content, alphabetically before file_path) to a home-directory path
    // 2. Failed Edit (is_error: true) that must NOT be credited
    let mut claude_parser = Parser::new();
    let mut claude_events = Vec::new();
    let claude_lines = [
        json!({
            "type": "assistant",
            "sessionId": "claude-1",
            "cwd": "/home/me/repo",
            "gitBranch": "feat/shared",
            "timestamp": "2026-12-15T06:00:00.000Z",
            "message": {
                "id": "m1",
                "role": "assistant",
                "content": [{
                    "type": "tool_use",
                    "id": "t1",
                    "name": "Write",
                    "input": {
                        "content": big_body,
                        "file_path": "/home/me/repo/src/big.rs"
                    }
                }]
            }
        })
        .to_string(),
        json!({
            "type": "user",
            "sessionId": "claude-1",
            "cwd": "/home/me/repo",
            "timestamp": "2026-12-15T06:00:01.000Z",
            "message": {
                "role": "user",
                "content": [{
                    "type": "tool_result",
                    "tool_use_id": "t1",
                    "is_error": false,
                    "content": "wrote file"
                }]
            }
        })
        .to_string(),
        json!({
            "type": "assistant",
            "sessionId": "claude-1",
            "cwd": "/home/me/repo",
            "timestamp": "2026-12-15T06:00:02.000Z",
            "message": {
                "id": "m2",
                "role": "assistant",
                "content": [{
                    "type": "tool_use",
                    "id": "t2",
                    "name": "Edit",
                    "input": {
                        "file_path": "/home/me/repo/src/failed.rs",
                        "old_string": "missing",
                        "new_string": "replacement"
                    }
                }]
            }
        })
        .to_string(),
        json!({
            "type": "user",
            "sessionId": "claude-1",
            "cwd": "/home/me/repo",
            "timestamp": "2026-12-15T06:00:03.000Z",
            "message": {
                "role": "user",
                "content": [{
                    "type": "tool_result",
                    "tool_use_id": "t2",
                    "is_error": true,
                    "content": "old_string not found"
                }]
            }
        })
        .to_string(),
    ];
    for (idx, line) in claude_lines.iter().enumerate() {
        claude_parser.record(
            AgentKind::Claude,
            idx as u64,
            line,
            &redactor,
            &mut claude_events,
        );
    }
    // Redaction in the index stays intact (`~` instead of `/home/me`).
    assert!(claude_events[0].text.contains("~/repo/src/big.rs"));
    assert!(!claude_events[0].text.contains("/home/me"));

    // Codex session with a > 4 KiB apply_patch touching two files.
    let mut codex_parser = Parser::new();
    let mut codex_events = Vec::new();
    let huge_patch = format!(
        "*** Begin Patch\n*** Update File: src/first.rs\n@@\n+{big_body}\n*** Add File: src/second.rs\n+fn second() {{}}\n*** End Patch"
    );
    let codex_lines = [
        json!({
            "timestamp": "2026-12-15T06:01:00.000Z",
            "type": "session_meta",
            "payload": {"id": "codex-1", "cwd": "/home/me/repo"}
        })
        .to_string(),
        json!({
            "timestamp": "2026-12-15T06:01:01.000Z",
            "type": "response_item",
            "payload": {
                "type": "custom_tool_call",
                "name": "apply_patch",
                "input": huge_patch
            }
        })
        .to_string(),
        json!({
            "timestamp": "2026-12-15T06:01:02.000Z",
            "type": "response_item",
            "payload": {
                "type": "custom_tool_call_output",
                "output": {"content": "patched", "success": true}
            }
        })
        .to_string(),
    ];
    for (idx, line) in codex_lines.iter().enumerate() {
        codex_parser.record(
            AgentKind::Codex,
            idx as u64,
            line,
            &redactor,
            &mut codex_events,
        );
    }

    let now = chrono::DateTime::parse_from_rfc3339("2026-12-15T06:05:00.000Z")
        .unwrap()
        .timestamp_millis();
    store.host(&local, "local", now).unwrap();
    store
        .apply(&Update {
            host: &local,
            agent: AgentKind::Claude,
            path: "/sessions/claude-1.jsonl",
            cursor: &Cursor {
                session_id: "h1:claude-1".into(),
                ident: "c1".into(),
                offset: 4,
                parser: claude_parser,
                counted: true,
            },
            events: &claude_events,
            usage: &[],
            restart: false,
        })
        .unwrap();
    store
        .apply(&Update {
            host: &local,
            agent: AgentKind::Codex,
            path: "/sessions/codex-1.jsonl",
            cursor: &Cursor {
                session_id: "h1:codex-1".into(),
                ident: "x1".into(),
                offset: 3,
                parser: codex_parser,
                counted: true,
            },
            events: &codex_events,
            usage: &[],
            restart: false,
        })
        .unwrap();

    // Home-redacted large write resolves to `src/big.rs`, and failed `src/failed.rs` is excluded.
    let claude_big = store
        .file_activity(&FileActivityQuery {
            host_id: Some("h1"),
            root: "/home/me/repo",
            home: Some("/home/me"),
            paths: &["src/big.rs".to_owned()],
            since: now - 3_600_000,
            now,
            limit: 10,
        })
        .unwrap();
    assert_eq!(claude_big.len(), 1);
    assert_eq!(claude_big[0].session.native_id, "claude-1");
    assert_eq!(claude_big[0].files[0].path, "src/big.rs");

    let claude_failed = store
        .file_activity(&FileActivityQuery {
            host_id: Some("h1"),
            root: "/home/me/repo",
            home: Some("/home/me"),
            paths: &["src/failed.rs".to_owned()],
            since: now - 3_600_000,
            now,
            limit: 10,
        })
        .unwrap();
    assert!(claude_failed.is_empty());

    // Without home, `~/...` is never joined onto session_cwd.
    assert_eq!(
        normalize_target("~/repo/src/big.rs", "/home/me/repo", "/home/me/repo", None).as_deref(),
        Some("~/repo/src/big.rs")
    );

    // Large apply_patch preserves both files past 4 KiB.
    let codex_second = store
        .file_activity(&FileActivityQuery {
            host_id: Some("h1"),
            root: "/home/me/repo",
            home: Some("/home/me"),
            paths: &["src/second.rs".to_owned()],
            since: now - 3_600_000,
            now,
            limit: 10,
        })
        .unwrap();
    assert_eq!(codex_second.len(), 1);
    assert_eq!(codex_second[0].session.native_id, "codex-1");

    // `sessions_under_agent` applies the agent filter BEFORE LIMIT.
    let only_claude = store
        .sessions_under_agent("h1", &["/home/me/repo"], Some(AgentKind::Claude), 1)
        .unwrap();
    assert_eq!(only_claude.len(), 1);
    assert_eq!(only_claude[0].native_id, "claude-1");
}
