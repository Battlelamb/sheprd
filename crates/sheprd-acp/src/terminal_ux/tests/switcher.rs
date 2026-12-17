use std::time::Duration;

use serde_json::json;
use sheprd_chat_protocol::{Agent, EndpointId, Entry, EntryId, EntryKind, thread::ThreadId};
use sheprd_daemon::{
    boot::BootId,
    protocol::{
        BootPolicy, ChatRecord, RunState, Spaces, StateSnapshot, TerminalId, TerminalRecord,
    },
};

use crate::terminal_ux::{
    WaitCondition,
    commands::{condition_matches, entries_to_preview_lines},
    scrollback_view::ScrollbackState,
    ssh::{SshOptions, backoff_delay, build_ssh_args},
    switcher::model::{
        BadgeKind, DisplayEntry, SessionTarget, SwitcherModel, badge_for_chat, badge_for_terminal,
        cycle_session_in_workspace, format_chat_preview, render_terminal_lines, resolve_target,
        workspace_for_cwd,
    },
};

fn sample_snapshot() -> StateSnapshot {
    let spaces = Spaces::from_value(json!({
        "format": 1,
        "workspaces": [
            { "id": "ws-api", "label": "api-server", "custom": true, "cwd": "/work/api" },
            { "id": "ws-web", "label": "web-app", "custom": true, "cwd": "/work/web" }
        ],
        "tabs": []
    }))
    .unwrap();

    let chat_working = ChatRecord {
        thread_id: ThreadId::random(),
        endpoint_id: EndpointId::random(),
        workspace_id: Some("ws-api".to_owned()),
        cwd: "/work/api".to_owned(),
        agent: Agent::Claude,
        adapter: 0,
        session_id: None,
        title: Some("Fix auth middleware".to_owned()),
        run_state: RunState::Working,
        blocked_reason: None,
        last_tool: Some("edit_file".to_owned()),
        auto_continue: true,
        auto_resume_turn_id: None,
        auto_resume_count: 0,
        queued_prompts: Vec::new(),
        last_boot_id: None,
        worker_pid: Some(100),
        archived: false,
        updated_at: 200,
    };

    let chat_approval = ChatRecord {
        thread_id: ThreadId::random(),
        endpoint_id: EndpointId::random(),
        workspace_id: Some("ws-api".to_owned()),
        cwd: "/work/api".to_owned(),
        agent: Agent::Codex,
        adapter: 0,
        session_id: None,
        title: Some("Deploy staging migration".to_owned()),
        run_state: RunState::Blocked,
        blocked_reason: Some("Run sqlx migrate".to_owned()),
        last_tool: Some("bash".to_owned()),
        auto_continue: true,
        auto_resume_turn_id: None,
        auto_resume_count: 0,
        queued_prompts: vec!["verify logs".to_owned()],
        last_boot_id: None,
        worker_pid: Some(101),
        archived: false,
        updated_at: 150,
    };

    let term_api = TerminalRecord {
        id: TerminalId::new("t-api-dev").unwrap(),
        workspace_id: Some("ws-api".to_owned()),
        label: Some("cargo-watch".to_owned()),
        labels: std::collections::BTreeMap::new(),
        cwd: "/work/api".to_owned(),
        argv: vec!["cargo".to_owned(), "watch".to_owned()],
        env: Vec::new(),
        cols: 120,
        rows: 40,
        title: None,
        foreground: None,
        reporter: None,
        osc7577: None,
        boot_policy: BootPolicy::AutoRestart,
        run_state: RunState::Running,
        last_boot_id: None,
        holder_pid: Some(200),
        exit_code: None,
        updated_at: 180,
        closed: false,
    };

    let term_web = TerminalRecord {
        id: TerminalId::new("t-web-vite").unwrap(),
        workspace_id: Some("ws-web".to_owned()),
        label: Some("vite-dev".to_owned()),
        labels: std::collections::BTreeMap::new(),
        cwd: "/work/web".to_owned(),
        argv: vec!["npm".to_owned(), "run".to_owned(), "dev".to_owned()],
        env: Vec::new(),
        cols: 100,
        rows: 30,
        title: None,
        foreground: None,
        reporter: None,
        osc7577: None,
        boot_policy: BootPolicy::Shell,
        run_state: RunState::Running,
        last_boot_id: None,
        holder_pid: Some(201),
        exit_code: None,
        updated_at: 190,
        closed: false,
    };

    StateSnapshot {
        seq: 42,
        boot_id: BootId::new("boot-test").unwrap(),
        spaces_version: 2,
        spaces,
        terminals: vec![term_api, term_web],
        chats: vec![chat_working, chat_approval],
    }
}

#[test]
fn switcher_groups_by_workspace_and_prioritizes_approval_and_working() {
    let snapshot = sample_snapshot();
    let model = SwitcherModel::new(snapshot, false);

    assert_eq!(model.items().len(), 4);
    assert_eq!(model.matched_indices().len(), 4);

    // First workspace header is `api-server` with 3 items, followed by `web-app` with 1 item.
    assert!(matches!(
        &model.display_entries()[0],
        DisplayEntry::WorkspaceHeader { label, count: 3, .. } if label == "api-server"
    ));
    assert!(matches!(
        &model.display_entries()[4],
        DisplayEntry::WorkspaceHeader { label, count: 1, .. } if label == "web-app"
    ));

    // Inside `api-server`, `◆ approval` sorts above `● working` which sorts above `$_ shell`.
    assert_eq!(model.items()[0].badge_text, "◆ approval");
    assert_eq!(model.items()[1].badge_text, "● working");
    assert_eq!(model.items()[2].badge_text, "$_ shell");
    assert_eq!(model.items()[3].display_name, "vite-dev");
}

#[test]
fn switcher_fuzzy_scoring_filters_and_ranks_matches() {
    let snapshot = sample_snapshot();
    let mut model = SwitcherModel::new(snapshot, false);

    model.set_query("auth".to_owned());
    assert_eq!(model.matched_indices().len(), 1);
    assert_eq!(
        model.selected_row().unwrap().display_name,
        "Fix auth middleware"
    );

    model.set_query("vite".to_owned());
    assert!(!model.matched_indices().is_empty());
    assert_eq!(model.selected_row().unwrap().display_name, "vite-dev");

    model.set_query("nonexistent-xyz".to_owned());
    assert!(model.matched_indices().is_empty());
    assert!(model.selected_row().is_none());

    model.clear_query();
    assert_eq!(model.matched_indices().len(), 4);
}

#[test]
fn resolves_targets_by_id_prefix_label_and_fuzzy() {
    let snapshot = sample_snapshot();
    let term_id = TerminalId::new("t-api-dev").unwrap();

    // Exact ID
    assert_eq!(
        resolve_target(&snapshot, "t-api-dev", false),
        Some(SessionTarget::Terminal(term_id.clone()))
    );
    // Unique ID prefix
    assert_eq!(
        resolve_target(&snapshot, "t-api", false),
        Some(SessionTarget::Terminal(term_id.clone()))
    );
    // Exact case-insensitive label
    assert_eq!(
        resolve_target(&snapshot, "CARGO-WATCH", false),
        Some(SessionTarget::Terminal(term_id.clone()))
    );
    // Fuzzy match when enabled
    assert_eq!(
        resolve_target(&snapshot, "migrat", true),
        Some(SessionTarget::Chat {
            thread_id: snapshot.chats[1].thread_id,
            endpoint_id: snapshot.chats[1].endpoint_id.clone(),
        })
    );
    // Fuzzy disabled returns None for partial non-ID title
    assert_eq!(resolve_target(&snapshot, "migrat", false), None);
}

#[test]
fn cycles_sessions_within_same_workspace_and_finds_workspace_by_cwd() {
    let snapshot = sample_snapshot();
    assert_eq!(
        workspace_for_cwd(&snapshot, "/work/api/crates/auth").as_deref(),
        Some("ws-api")
    );
    assert_eq!(
        workspace_for_cwd(&snapshot, "/work/web").as_deref(),
        Some("ws-web")
    );
    assert_eq!(workspace_for_cwd(&snapshot, "/elsewhere"), None);

    let first = SessionTarget::Chat {
        thread_id: snapshot.chats[1].thread_id,
        endpoint_id: snapshot.chats[1].endpoint_id.clone(),
    };
    let second = cycle_session_in_workspace(&snapshot, &first, true).unwrap();
    let third = cycle_session_in_workspace(&snapshot, &second, true).unwrap();
    let wrapped = cycle_session_in_workspace(&snapshot, &third, true).unwrap();
    assert_eq!(wrapped, first);
    assert_eq!(
        cycle_session_in_workspace(&snapshot, &first, false),
        Some(third)
    );
}

#[test]
fn badges_and_preview_formatting_render_cleanly() {
    assert_eq!(
        badge_for_chat(RunState::Working),
        ("● working", BadgeKind::Working)
    );
    assert_eq!(
        badge_for_chat(RunState::Blocked),
        ("◆ approval", BadgeKind::Approval)
    );
    assert_eq!(
        badge_for_chat(RunState::Resuming),
        ("↻ resuming", BadgeKind::Resuming)
    );
    assert_eq!(badge_for_chat(RunState::Idle), ("○ idle", BadgeKind::Idle));
    assert_eq!(
        badge_for_terminal(RunState::Running),
        ("$_ shell", BadgeKind::Shell)
    );

    let raw_ansi = b"\x1b[32mline one\x1b[0m\r\nline two\r\n\x1b[1mline three\x1b[0m\r\n";
    let lines = render_terminal_lines(raw_ansi, 80, 24, Some(2));
    assert_eq!(lines, vec!["line two".to_owned(), "line three".to_owned()]);

    let snapshot = sample_snapshot();
    let entries = vec![
        Entry {
            id: EntryId(1),
            kind: EntryKind::User {
                text: "Run migrations".to_owned(),
                files: 0,
                note: None,
                guest: None,
            },
        },
        Entry {
            id: EntryId(2),
            kind: EntryKind::Agent {
                text: "Ready to run sqlx migrate.".to_owned(),
            },
        },
    ];
    let transcript_lines = entries_to_preview_lines(&entries, 10);
    let preview = format_chat_preview(&snapshot.chats[1], &transcript_lines);
    assert!(preview.iter().any(|l| l.contains("◆ approval")));
    assert!(preview.iter().any(|l| l.contains("Run sqlx migrate")));
    assert!(preview.iter().any(|l| l.contains("> Run migrations")));
}

#[test]
fn scrollback_view_state_supports_navigation_search_and_selection() {
    let mut state = ScrollbackState::new(vec![
        "alpha line".to_owned(),
        "beta warning".to_owned(),
        "gamma ok".to_owned(),
        "delta warning".to_owned(),
    ]);
    assert_eq!(state.cursor, 3);
    state.move_cursor(-2, 2);
    assert_eq!(state.cursor, 1);

    state.anchor = Some(1);
    state.move_cursor(1, 2);
    assert_eq!(state.selected_text(), "beta warning\ngamma ok");

    state.search_query = "warning".to_owned();
    state.jump_search(true);
    assert_eq!(state.cursor, 3);
    state.jump_search(false);
    assert_eq!(state.cursor, 1);
}

#[test]
fn ssh_args_backoff_and_wait_conditions_behave_as_specified() {
    let args = build_ssh_args(&SshOptions {
        host: "devbox".to_owned(),
        target: Some("api".to_owned()),
        ssh_args: vec!["-p".to_owned(), "2222".to_owned()],
    });
    assert_eq!(
        args,
        vec![
            "-T",
            "-p",
            "2222",
            "--",
            "devbox",
            "env SHEPRD_CHAT_MUX_VERSION=3 sheprd-acp multiplex",
        ]
    );

    assert_eq!(backoff_delay(0), Duration::from_millis(250));
    assert_eq!(backoff_delay(1), Duration::from_millis(500));
    assert_eq!(backoff_delay(2), Duration::from_millis(1000));
    assert_eq!(backoff_delay(20), Duration::from_millis(10_000));

    assert!(condition_matches(WaitCondition::Idle, RunState::Idle));
    assert!(!condition_matches(WaitCondition::Idle, RunState::Working));
    assert!(condition_matches(WaitCondition::Blocked, RunState::Blocked));
    assert!(condition_matches(WaitCondition::Exit, RunState::Exited));
    assert!(condition_matches(WaitCondition::Exit, RunState::Crashed));
}
