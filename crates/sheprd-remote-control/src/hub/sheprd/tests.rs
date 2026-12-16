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
