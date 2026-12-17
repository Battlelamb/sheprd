use std::io::Cursor;

use sheprd_session::spaces::{Tab, TabEdit, Workspace};

use super::*;

#[test]
fn stream_kind_tags_match_multiplex_v3_spec() {
    assert_eq!(StreamKind::Chat.tag(), 0x01);
    assert_eq!(StreamKind::Terminal.tag(), 0x02);
    assert_eq!(StreamKind::from_tag(0x01), Some(StreamKind::Chat));
    assert_eq!(StreamKind::from_tag(0x02), Some(StreamKind::Terminal));
    assert_eq!(StreamKind::from_tag(0x00), None);
    assert!(matches!(
        StreamKind::try_from(0xFF),
        Err(Error::InvalidFrameTag(0xFF))
    ));
}

#[test]
fn enum_string_conversions_roundtrip() {
    for state in [
        RunState::Idle,
        RunState::Running,
        RunState::Working,
        RunState::Blocked,
        RunState::Resuming,
        RunState::Exited,
        RunState::Crashed,
        RunState::Lost,
    ] {
        assert_eq!(state.to_string().parse::<RunState>().unwrap(), state);
    }
    assert!(matches!(
        "bogus".parse::<RunState>(),
        Err(Error::InvalidState {
            field: "run_state",
            ..
        })
    ));

    for policy in [
        BootPolicy::Shell,
        BootPolicy::AutoRestart,
        BootPolicy::Confirm,
    ] {
        assert_eq!(policy.to_string().parse::<BootPolicy>().unwrap(), policy);
    }
    assert!(matches!(
        "bogus".parse::<BootPolicy>(),
        Err(Error::InvalidState {
            field: "boot_policy",
            ..
        })
    ));

    for kind in [
        ShutdownKind::Graceful,
        ShutdownKind::Upgrade,
        ShutdownKind::Unexpected,
    ] {
        assert_eq!(kind.to_string().parse::<ShutdownKind>().unwrap(), kind);
    }
    assert!(matches!(
        "bogus".parse::<ShutdownKind>(),
        Err(Error::InvalidState {
            field: "last_shutdown_kind",
            ..
        })
    ));
}

#[test]
fn stream0_frames_roundtrip_over_length_prefixed_wire() {
    let term_id = TerminalId::new("term-1").unwrap();
    let ws = Workspace {
        id: "space-1".into(),
        label: "sheprd".into(),
        custom: true,
        cwd: "/repo".into(),
    };
    let tab = Tab {
        id: "tab-1".into(),
        workspace_id: "space-1".into(),
        title: "zsh".into(),
        name: None,
        names: Default::default(),
        panes: sheprd_session::panes::Panes::single(term_id.clone()),
        zoomed: None,
    };

    let frames = vec![
        ClientFrame::Hello(Hello {
            client: ClientKind::Cli,
            version: VERSION,
            revision: REVISION,
            after_seq: Some(42),
        }),
        ClientFrame::Request(Request {
            id: CommandId::random(),
            op: Op::EditSpaces {
                edits: vec![
                    Edit::KeepWorkspace(ws),
                    Edit::OpenTab(tab),
                    Edit::Tab {
                        id: "tab-1".into(),
                        edit: TabEdit::Rename {
                            name: Some("dev".into()),
                        },
                    },
                ],
            },
        }),
        ClientFrame::Request(Request {
            id: CommandId::random(),
            op: Op::SpawnTerminal {
                workspace_id: Some("space-1".into()),
                cwd: "/repo".into(),
                argv: vec!["cargo".into(), "watch".into()],
                env: vec![("RUST_LOG".into(), "info".into())],
                cols: 120,
                rows: 40,
                boot_policy: BootPolicy::AutoRestart,
                label: Some("watcher".into()),
                labels: BTreeMap::from([("sheprd.archive".into(), "/repo/wt".into())]),
            },
        }),
        ClientFrame::Request(Request {
            id: CommandId::random(),
            op: Op::CreateChat {
                workspace_id: Some("space-1".into()),
                cwd: "/repo".into(),
                agent: Agent::Claude,
                model: Some("opus".into()),
                mode: Some("plan".into()),
                auto_accept: true,
                prompt: Some("fix build".into()),
                title: Some("Build fix".into()),
                resume_session_id: Some("sess-1".into()),
                continue_from: None,
                find_file: Some("/tmp/find.json".into()),
            },
        }),
        ClientFrame::Request(Request {
            id: CommandId::random(),
            op: Op::DrainAndReload,
        }),
    ];

    let mut wire = Vec::new();
    for frame in &frames {
        write_frame(&mut wire, frame).unwrap();
    }

    let mut reader = Cursor::new(wire);
    for expected in &frames {
        let actual: ClientFrame = read_frame(&mut reader).unwrap().unwrap();
        assert_eq!(&actual, expected);
    }
    assert_eq!(read_frame::<_, ClientFrame>(&mut reader).unwrap(), None);
}

#[test]
fn server_frames_and_state_snapshot_roundtrip() {
    let boot_id = BootId::new("boot-abc").unwrap();
    let term = TerminalRecord {
        id: TerminalId::new("term-42").unwrap(),
        workspace_id: Some("space-1".into()),
        label: Some("server".into()),
        labels: BTreeMap::new(),
        cwd: "/work".into(),
        argv: vec!["npm".into(), "run".into(), "dev".into()],
        env: vec![],
        cols: 100,
        rows: 30,
        title: Some("vite".into()),
        foreground: None,
        reporter: None,
        osc7577: Some(ResumeCommand {
            argv: vec!["vim".into(), "src/lib.rs".into()],
            cwd: Some("/work".into()),
            pid: 999,
            time: 1_700_000_000,
        }),
        boot_policy: BootPolicy::AutoRestart,
        run_state: RunState::Running,
        last_boot_id: Some(boot_id.clone()),
        holder_pid: Some(1234),
        exit_code: None,
        updated_at: 1_700_000_123,
        closed: false,
    };
    let chat = ChatRecord {
        thread_id: ThreadId::random(),
        endpoint_id: EndpointId::random(),
        workspace_id: Some("space-1".into()),
        cwd: "/work".into(),
        agent: Agent::Codex,
        adapter: 1,
        session_id: Some("sess-99".into()),
        title: Some("Refactor store".into()),
        run_state: RunState::Working,
        blocked_reason: None,
        last_tool: Some("bash".into()),
        auto_continue: true,
        auto_resume_turn_id: Some("turn-1".into()),
        auto_resume_count: 0,
        queued_prompts: vec!["run tests next".into()],
        last_boot_id: Some(boot_id.clone()),
        worker_pid: Some(5678),
        archived: false,
        updated_at: 1_700_000_456,
    };
    let snapshot = StateSnapshot {
        seq: 7,
        boot_id: boot_id.clone(),
        spaces_version: 3,
        spaces: Spaces::default(),
        terminals: vec![term.clone()],
        chats: vec![chat.clone()],
    };

    let frames = vec![
        ServerFrame::Welcome(Welcome {
            version: VERSION,
            revision: REVISION,
            boot_id,
            daemon_version: "0.1.0".into(),
            seq: 7,
        }),
        ServerFrame::Reply(Reply {
            id: CommandId::random(),
            seq: 7,
            result: Ok(ReplyBody::State(Box::new(snapshot))),
        }),
        ServerFrame::Reply(Reply {
            id: CommandId::random(),
            seq: 8,
            result: Err(RpcError::new(RpcErrorCode::NotFound, "unknown terminal")),
        }),
        ServerFrame::Event(Event {
            seq: 9,
            kind: EventKind::RevivalProgress {
                total: 4,
                completed: 3,
                failed: 1,
            },
        }),
    ];

    let mut wire = Vec::new();
    for frame in &frames {
        write_frame(&mut wire, frame).unwrap();
    }

    let mut reader = Cursor::new(wire);
    for expected in &frames {
        let actual: ServerFrame = read_frame(&mut reader).unwrap().unwrap();
        assert_eq!(&actual, expected);
    }
}

#[test]
fn frame_limits_and_malformed_frames_are_rejected() {
    // Empty frame (length 0)
    let mut empty = Cursor::new(0u32.to_le_bytes());
    assert!(read_frame::<_, ClientFrame>(&mut empty).is_err());

    // Oversized frame length (> 16 MiB)
    let too_big = (MAX_FRAME_SIZE as u32 + 1).to_le_bytes();
    let mut oversize = Cursor::new(too_big);
    assert!(read_frame::<_, ClientFrame>(&mut oversize).is_err());

    // Truncated header
    let mut short = Cursor::new([1u8, 0]);
    assert!(read_frame::<_, ClientFrame>(&mut short).is_err());
}

#[test]
fn update_terminal_meta_distinguishes_omitted_clear_and_set_label() {
    let id = TerminalId::new("term-7").unwrap();

    let unchanged = Op::UpdateTerminalMeta {
        id: id.clone(),
        boot_policy: Some(BootPolicy::Confirm),
        label: None,
    };
    let unchanged_json = serde_json::to_string(&unchanged).unwrap();
    assert!(!unchanged_json.contains("\"label\""));
    assert_eq!(
        serde_json::from_str::<Op>(&unchanged_json).unwrap(),
        unchanged
    );

    let clear = Op::UpdateTerminalMeta {
        id: id.clone(),
        boot_policy: None,
        label: Some(None),
    };
    let clear_json = serde_json::to_string(&clear).unwrap();
    assert!(clear_json.contains("\"label\":null"));
    assert_eq!(serde_json::from_str::<Op>(&clear_json).unwrap(), clear);

    let set = Op::UpdateTerminalMeta {
        id,
        boot_policy: None,
        label: Some(Some("dev-server".into())),
    };
    let set_json = serde_json::to_string(&set).unwrap();
    assert!(set_json.contains("\"label\":\"dev-server\""));
    assert_eq!(serde_json::from_str::<Op>(&set_json).unwrap(), set);
}
