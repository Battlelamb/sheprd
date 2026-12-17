use super::*;
use sheprd_chat_protocol::{EndpointId, thread::ThreadId};
use sheprd_daemon::{boot::BootId, protocol::RunState};
use sheprd_session::spaces::Spaces;

#[test]
fn projects_daemon_spaces_terminals_and_chats() {
    let mut spaces = Spaces::default();
    spaces
        .apply(Edit::KeepWorkspace(SpaceWorkspace {
            id: "w1".to_owned(),
            label: "App".to_owned(),
            custom: true,
            cwd: "/repo/app".to_owned(),
        }))
        .unwrap();
    let tid = TerminalId::new("sheprd-111").unwrap();
    let thread = ThreadId::random();
    let endpoint = EndpointId::random();
    let snapshot = StateSnapshot {
        seq: 3,
        boot_id: BootId::new("boot-1").unwrap(),
        spaces_version: 1,
        spaces,
        terminals: vec![TerminalRecord {
            id: tid,
            workspace_id: Some("w1".to_owned()),
            label: Some("dev".to_owned()),
            labels: BTreeMap::new(),
            cwd: "/repo/app".to_owned(),
            argv: Vec::new(),
            env: Vec::new(),
            cols: 80,
            rows: 24,
            title: Some("zsh".to_owned()),
            foreground: None,
            reporter: None,
            osc7577: None,
            boot_policy: BootPolicy::Shell,
            run_state: RunState::Running,
            last_boot_id: None,
            holder_pid: Some(100),
            exit_code: None,
            updated_at: 1,
            closed: false,
        }],
        chats: vec![ChatRecord {
            thread_id: thread,
            endpoint_id: endpoint.clone(),
            workspace_id: Some("w1".to_owned()),
            cwd: "/repo/app".to_owned(),
            agent: Agent::Claude,
            adapter: 0,
            session_id: None,
            title: Some("Fix bug".to_owned()),
            run_state: RunState::Working,
            blocked_reason: None,
            last_tool: None,
            auto_continue: true,
            auto_resume_turn_id: None,
            auto_resume_count: 0,
            queued_prompts: Vec::new(),
            last_boot_id: None,
            worker_pid: Some(200),
            archived: false,
            updated_at: 2,
        }],
    };
    let layout = project_state_snapshot(&snapshot);
    assert!(layout.connected);
    assert_eq!(layout.working, 1);
    assert_eq!(layout.workspaces.len(), 1);
    let ws = &layout.workspaces[0];
    assert_eq!(ws.id, "sheprd-ws:w1");
    assert_eq!(ws.label, "App");
    assert_eq!(ws.terminals.len(), 1);
    assert_eq!(ws.terminals[0].panes[0].pane, "sheprd:sheprd-111");
    assert_eq!(ws.chats.len(), 1);
    assert_eq!(ws.chats[0].endpoint, endpoint);
    assert_eq!(ws.chats[0].title, "Fix bug");
    assert_eq!(
        core::backend_tabs(ws),
        Some(vec![
            "sheprd-tab:sheprd-111".to_owned(),
            format!("sheprd-tab:chat:{thread}"),
        ])
    );
    assert!(is_workspace(&ws.id));
    assert!(is_workspace(SHEPRD_UNLISTED));
    assert!(owns_params(&json!({ "workspace_id": SHEPRD_UNLISTED })));
    assert_eq!(parse_chat_pane(&ws.chats[0].pane), Some(thread));
    assert_eq!(parse_chat_tab(&ws.chats[0].tab), Some(thread));
}

#[test]
fn encodes_phone_and_legacy_terminal_keys_and_bracketed_paste() {
    let mut emu = sheprd_terminal::Emulator::new(Size::new(80, 24).unwrap(), 100);
    assert_eq!(
        emu.encode(&screen::parse_key_event("enter").unwrap()),
        b"\r"
    );
    assert_eq!(
        emu.encode(&screen::parse_key_event("Enter").unwrap()),
        b"\r"
    );
    assert_eq!(
        emu.encode(&screen::parse_key_event("ctrl+c").unwrap()),
        b"\x03"
    );
    assert_eq!(
        emu.encode(&screen::parse_key_event("C-c").unwrap()),
        b"\x03"
    );
    assert_eq!(
        emu.encode(&screen::parse_key_event("up").unwrap()),
        b"\x1b[A"
    );
    assert_eq!(
        emu.encode(&screen::parse_key_event("f5").unwrap()),
        b"\x1b[15~"
    );
    assert!(screen::parse_key_event("unknown-key").is_err());

    // Enable bracketed paste mode (?2004h) via live-sanitized scrollback
    // (preserving ?2004h while stripping DA1 queries) and verify Paste wraps text.
    let sanitized =
        sheprd_daemon::scrollback::sanitize_live_scrollback(b"\x1b[c\x1b[?2004hprompt$ ");
    emu.feed(&sanitized);
    assert_eq!(
        emu.encode(&sheprd_backend::ClientPaneInputEvent::Paste(
            "echo hi\n".to_owned()
        )),
        b"\x1b[200~echo hi\n\x1b[201~"
    );
    assert!(owns_params(&json!({ "workspace_id": "sheprd-ws:w1" })));
    assert!(owns_params(&json!({ "tab_id": "sheprd-tab:t1" })));
    assert!(owns_params(&json!({ "pane_id": "sheprd:sheprd-1" })));
}

#[test]
fn emulator_screen_read_honors_scroll_since_and_recent() {
    let mut emu = sheprd_terminal::Emulator::new(Size::new(40, 4).unwrap(), 100);
    let mut lines = core::lines::Lines::default();
    for i in 1..=10 {
        let line = format!("line-{i}\r\n");
        lines.pushed(core::screen::feed(&mut emu, line.as_bytes()));
    }
    let scrolled = core::screen::read(&mut emu, &json!({"scroll": 3}), &lines);
    assert_eq!(scrolled["read"]["scroll"], 3);
    assert!(scrolled["read"]["history"].as_u64().unwrap() >= 3);
    let recent = core::screen::read(&mut emu, &json!({"source": "recent", "lines": 5}), &lines);
    assert!(recent["read"]["text"].as_str().unwrap().contains("line-10"));
}

#[test]
fn terminal_chat_endpoint_projects_as_chat_and_moved_tab_survives_old_workspace_close() {
    let mut spaces = Spaces::default();
    for (id, label, cwd) in [("w1", "Alpha", "/repo/a"), ("w2", "Beta", "/repo/b")] {
        spaces
            .apply(Edit::KeepWorkspace(SpaceWorkspace {
                id: id.to_owned(),
                label: label.to_owned(),
                custom: true,
                cwd: cwd.to_owned(),
            }))
            .unwrap();
    }
    let moved_tid = TerminalId::new("sheprd-moved").unwrap();
    let chat_tid = TerminalId::new("sheprd-autochat").unwrap();
    let agent_tid = TerminalId::new("sheprd-agent").unwrap();
    spaces
        .apply(Edit::OpenTab(sheprd_session::spaces::Tab {
            id: "tab-moved".to_owned(),
            workspace_id: "w2".to_owned(),
            title: String::new(),
            panes: sheprd_session::panes::Panes::single(moved_tid.clone()),
            name: Some("Moved".to_owned()),
            names: BTreeMap::new(),
            zoomed: None,
        }))
        .unwrap();

    let chat_endpoint = EndpointId::random();
    let mut chat_labels = BTreeMap::new();
    chat_labels.insert(TOKEN.to_owned(), chat_endpoint.to_string());
    let snapshot = StateSnapshot {
        seq: 5,
        boot_id: BootId::new("boot-2").unwrap(),
        spaces_version: 2,
        spaces,
        terminals: vec![
            TerminalRecord {
                id: moved_tid.clone(),
                // Original workspace was w1, but its shared tab moved to w2.
                workspace_id: Some("w1".to_owned()),
                label: Some("moved-shell".to_owned()),
                labels: BTreeMap::new(),
                cwd: "/repo/a".to_owned(),
                argv: Vec::new(),
                env: Vec::new(),
                cols: 80,
                rows: 24,
                title: None,
                foreground: None,
                reporter: None,
                osc7577: None,
                boot_policy: BootPolicy::Shell,
                run_state: RunState::Running,
                last_boot_id: None,
                holder_pid: Some(101),
                exit_code: None,
                updated_at: 1,
                closed: false,
            },
            TerminalRecord {
                id: chat_tid.clone(),
                workspace_id: Some("w1".to_owned()),
                label: Some("Auto Chat".to_owned()),
                labels: chat_labels,
                cwd: "/repo/a".to_owned(),
                argv: Vec::new(),
                env: Vec::new(),
                cols: 80,
                rows: 24,
                title: Some("Auto Chat".to_owned()),
                foreground: Some(sheprd_backend::Process {
                    pid: 102,
                    name: "sheprd-acp".to_owned(),
                    argv: vec!["sheprd-acp".to_owned()],
                }),
                reporter: Some("claude".to_owned()),
                osc7577: None,
                boot_policy: BootPolicy::Shell,
                run_state: RunState::Working,
                last_boot_id: None,
                holder_pid: Some(102),
                exit_code: None,
                updated_at: 2,
                closed: false,
            },
            TerminalRecord {
                id: agent_tid.clone(),
                workspace_id: Some("w1".to_owned()),
                label: Some("Claude CLI".to_owned()),
                labels: BTreeMap::new(),
                cwd: "/repo/a".to_owned(),
                argv: Vec::new(),
                env: Vec::new(),
                cols: 80,
                rows: 24,
                title: Some("claude".to_owned()),
                foreground: None,
                reporter: Some("claude".to_owned()),
                osc7577: None,
                boot_policy: BootPolicy::Shell,
                run_state: RunState::Blocked,
                last_boot_id: None,
                holder_pid: Some(103),
                exit_code: None,
                updated_at: 3,
                closed: false,
            },
        ],
        chats: Vec::new(),
    };

    // 1. Terminal with TOKEN label projects as a phone ChatRow with endpoint + status,
    //    and non-chat terminal with ProgramStatus populates TerminalAgent.
    let layout = project_state_snapshot(&snapshot);
    assert_eq!(layout.working, 1);
    let w1 = layout.workspace("sheprd-ws:w1").unwrap();
    assert_eq!(w1.chats.len(), 1);
    assert_eq!(w1.chats[0].endpoint, chat_endpoint);
    assert_eq!(w1.chats[0].pane, "sheprd:sheprd-autochat");
    assert_eq!(w1.chats[0].status, AgentStatus::Working);
    assert_eq!(w1.terminals.len(), 1);
    assert_eq!(
        w1.terminals[0].agent.as_ref().map(|a| a.status),
        Some(AgentStatus::Blocked)
    );

    // 2. Closing w1 kills w1's own terminals (chat_tid + agent_tid) and forgets w1,
    //    but NEVER kills moved_tid whose shared tab now lives in w2!
    let (w1_terms, w1_chats, forget_w1) = workspace_close_targets(&snapshot, "sheprd-ws:w1");
    assert!(!w1_terms.contains(&moved_tid));
    assert!(w1_terms.contains(&chat_tid));
    assert!(w1_terms.contains(&agent_tid));
    assert!(w1_chats.is_empty());
    assert_eq!(forget_w1.as_deref(), Some("w1"));

    // 3. Closing w2 targets moved_tid.
    let (w2_terms, _, forget_w2) = workspace_close_targets(&snapshot, "sheprd-ws:w2");
    assert_eq!(w2_terms, vec![moved_tid]);
    assert_eq!(forget_w2.as_deref(), Some("w2"));
}

#[test]
fn t3_landing_spawns_chat_argv_with_endpoint_env_and_token_label() {
    let landing = Landing::T3 {
        program: "/bin/sheprd-acp".into(),
        token: "/home/me/.sheprd-t3-token".into(),
    };
    let spawn = landing_spawn_args(&landing).unwrap();
    let endpoint = spawn
        .labels
        .get(TOKEN)
        .expect("TOKEN label must advertise the T3 chat endpoint");
    assert_eq!(
        spawn.argv,
        vec![
            "/bin/sheprd-acp",
            "t3",
            "--new",
            "--token-file",
            "/home/me/.sheprd-t3-token",
            "--endpoint",
            endpoint.as_str(),
        ]
    );
    assert_eq!(spawn.env, vec![(ENDPOINT_ENV.to_owned(), endpoint.clone())]);
}
