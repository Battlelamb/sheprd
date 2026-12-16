use std::{
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

use serde_json::json;
use sheprd_chat_protocol::{EndpointId, thread::ThreadId};
use sheprd_daemon::{
    boot::BootId,
    protocol::{BootPolicy, RunState, Spaces, StateSnapshot, TerminalId, TerminalRecord},
};

use crate::terminal_ux::{
    WaitCondition,
    attach_pty::{AltScreenTracker, Osc52Filter, TERMINAL_MODE_RESET, dedup_early_live_output},
    commands::{resolve_path_against, validate_wait_condition},
    switcher::{
        model::{SessionTarget, SwitcherModel, sanitize_display_text},
        target_workspace_and_cwd,
    },
};

#[test]
fn dedup_early_live_output_drops_overlapping_scrollback_bytes() {
    let early = vec![
        (10, b"0123456789".to_vec()),
        (15, b"abcde".to_vec()),
        (20, b"FGHIJ".to_vec()),
    ];
    // Scrollback already covers bytes up to seq 12 -> keep `cde` + `FGHIJ`.
    assert_eq!(dedup_early_live_output(12, &early), b"cdeFGHIJ");
    // Scrollback covers everything up to seq 20 -> nothing duplicated.
    assert!(dedup_early_live_output(20, &early).is_empty());
    // Scrollback empty -> keep everything.
    assert_eq!(dedup_early_live_output(0, &early), b"0123456789abcdeFGHIJ");
}

#[test]
fn osc52_filter_strips_clipboard_writes_across_chunks_and_preserves_other_escapes() {
    let mut filter = Osc52Filter::new(false);
    // BEL-terminated OSC 52 stripped, surrounding text + truecolor + OSC 7 preserved.
    let input = b"before\x1b]52;c;ZXZpbA==\x07\x1b[38;2;1;2;3mmid\x1b]7;file:///tmp\x07after";
    assert_eq!(
        filter.filter(input),
        b"before\x1b[38;2;1;2;3mmid\x1b]7;file:///tmp\x07after"
    );

    // ST-terminated OSC 52 split across chunks is stripped cleanly.
    let mut out = Vec::new();
    out.extend_from_slice(&filter.filter(b"hello\x1b]5"));
    out.extend_from_slice(&filter.filter(b"2;c;c2VjcmV0"));
    out.extend_from_slice(&filter.filter(b"\x1b\\world"));
    assert_eq!(out, b"helloworld");

    // C1 OSC 52 (`0x9d`) and UTF-8-encoded C1 OSC 52 (`0xc2 0x9d` = U+009D) are stripped.
    assert_eq!(filter.filter(b"a\x9d52;c;eA==\x9cb"), b"ab");
    assert_eq!(filter.filter(b"x\xc2\x9d52;c;cHdu\x07y"), b"xy");
    assert_eq!(filter.filter(b"p\xc2\x9d52;c;cHdu\xc2\x9cq"), b"pq");
    // Legitimate U+00A0..U+00BF (`0xc2 0xa0..0xbf`) passes through untouched.
    let nbsp = "a\u{00a0}52;ok".as_bytes();
    assert_eq!(filter.filter(nbsp), nbsp);

    // Valid UTF-8 containing continuation byte `0x9d` (e.g. `”` = e2 80 9d)
    // followed by `52;` must NEVER be mistaken for C1 OSC 52!
    let quoted = "say \u{201d}52;hello world\u{201d}".as_bytes();
    assert_eq!(filter.filter(quoted), quoted);
    // Also holds when split across chunk boundaries inside the UTF-8 sequence.
    let mut split_out = Vec::new();
    split_out.extend_from_slice(&filter.filter(&quoted[..6]));
    split_out.extend_from_slice(&filter.filter(&quoted[6..]));
    assert_eq!(split_out, quoted);

    // Explicit opt-in passes OSC 52 untouched.
    let mut allowed = Osc52Filter::new(true);
    let raw = b"ok\x1b]52;c;aGk=\x07!";
    assert_eq!(allowed.filter(raw), raw);
}

#[test]
fn sanitize_display_text_strips_osc_csi_and_control_escapes_from_paths_and_branches() {
    let malicious_cwd = "/tmp/\x1b]52;c;cGFzdGU=\x07project\x1b[31m\r\n";
    assert_eq!(sanitize_display_text(malicious_cwd), "/tmp/project");

    let malicious_branch = "main\x1b]2;pwn\x1b\\\x07";
    assert_eq!(sanitize_display_text(malicious_branch), "main");
}

#[test]
fn alt_screen_tracker_detects_enter_and_leave_across_chunk_splits() {
    let mut tracker = AltScreenTracker::default();
    assert!(!tracker.is_active());
    tracker.feed(b"normal\x1b[?10");
    assert!(!tracker.is_active());
    tracker.feed(b"49hvim screen");
    assert!(tracker.is_active());
    tracker.feed(b"bye\x1b[?1049lprompt$ ");
    assert!(!tracker.is_active());

    // Already-running fullscreen app whose sanitized scrollback ends with
    // `REPLAY_RESET_SUFFIX`: stripping the synthetic suffix preserves alt-screen detection.
    let sanitized = sheprd_daemon::scrollback::sanitize_replay(b"\x1b[?1049hvim buffer");
    let body = sanitized
        .strip_suffix(sheprd_daemon::scrollback::REPLAY_RESET_SUFFIX)
        .unwrap_or(&sanitized);
    tracker.feed(body);
    assert!(tracker.is_active());
}

#[test]
fn relative_cli_cwd_resolves_against_caller_base_directory() {
    let base = Path::new("/caller/project");
    assert_eq!(
        resolve_path_against(base, Some(Path::new("sub/dir"))),
        Path::new("/caller/project/sub/dir")
    );
    assert_eq!(
        resolve_path_against(base, Some(Path::new("/abs/dir"))),
        Path::new("/abs/dir")
    );
    assert_eq!(
        resolve_path_against(base, None),
        Path::new("/caller/project")
    );
}

#[test]
fn remote_switcher_creation_never_uses_local_machine_cwd() {
    let empty_snapshot = StateSnapshot {
        seq: 1,
        boot_id: BootId::new("boot-remote").unwrap(),
        spaces_version: 0,
        spaces: Spaces::default(),
        terminals: Vec::new(),
        chats: Vec::new(),
    };
    let model = SwitcherModel::new(empty_snapshot, false);
    assert_eq!(
        target_workspace_and_cwd(&model, true),
        (None, "~".to_owned())
    );

    let spaces = Spaces::from_value(json!({
        "format": 1,
        "workspaces": [
            { "id": "ws-rem", "label": "remote-repo", "custom": true, "cwd": "/srv/app" }
        ],
        "tabs": []
    }))
    .unwrap();
    let with_ws = StateSnapshot {
        seq: 2,
        boot_id: BootId::new("boot-remote").unwrap(),
        spaces_version: 1,
        spaces,
        terminals: Vec::new(),
        chats: Vec::new(),
    };
    let ws_model = SwitcherModel::new(with_ws, false);
    assert_eq!(
        target_workspace_and_cwd(&ws_model, true),
        (Some("ws-rem".to_owned()), "/srv/app".to_owned())
    );
}

#[test]
fn v3_stream_pair_closes_on_drop() {
    let closed = Arc::new(AtomicBool::new(false));
    let flag = Arc::clone(&closed);
    let mux = crate::multiplex::v3::V3Mux::client();
    let stream = mux.stream_zero();
    {
        let pair = crate::terminal_ux::transport::StreamPair::from_v3(stream);
        let (_r, _w, _guard) = pair.into_parts();
        flag.store(true, Ordering::Release);
    }
    assert!(closed.load(Ordering::Acquire));
}

#[test]
fn terminal_wait_rejects_unsupported_idle_and_blocked_conditions() {
    let term = SessionTarget::Terminal(TerminalId::new("t-1").unwrap());
    assert!(validate_wait_condition(&term, WaitCondition::Exit).is_ok());
    assert!(validate_wait_condition(&term, WaitCondition::Idle).is_err());
    assert!(validate_wait_condition(&term, WaitCondition::Blocked).is_err());

    let chat = SessionTarget::Chat {
        thread_id: ThreadId::random(),
        endpoint_id: EndpointId::random(),
    };
    assert!(validate_wait_condition(&chat, WaitCondition::Exit).is_ok());
    assert!(validate_wait_condition(&chat, WaitCondition::Idle).is_ok());
    assert!(validate_wait_condition(&chat, WaitCondition::Blocked).is_ok());
}

#[test]
fn terminal_mode_reset_leaves_alt_screen_disables_mouse_paste_and_shows_cursor() {
    let reset = std::str::from_utf8(TERMINAL_MODE_RESET).unwrap();
    assert!(reset.contains("\x1b[?1049l"));
    assert!(reset.contains("\x1b[?1000l"));
    assert!(reset.contains("\x1b[?1006l"));
    assert!(reset.contains("\x1b[?2004l"));
    assert!(reset.contains("\x1b[?25h"));
    assert!(reset.contains("\x1b[0m"));
}

#[test]
fn switcher_select_target_preserves_workspace_and_cwd_for_prefix_c() {
    let spaces = Spaces::from_value(json!({
        "format": 1,
        "workspaces": [
            { "id": "ws-a", "label": "alpha", "custom": true, "cwd": "/work/alpha" },
            { "id": "ws-b", "label": "beta", "custom": true, "cwd": "/work/beta" }
        ],
        "tabs": []
    }))
    .unwrap();
    let term_a = TerminalRecord {
        id: TerminalId::new("t-alpha").unwrap(),
        workspace_id: Some("ws-a".to_owned()),
        label: Some("alpha-sh".to_owned()),
        cwd: "/work/alpha".to_owned(),
        argv: Vec::new(),
        env: Vec::new(),
        cols: 80,
        rows: 24,
        title: None,
        osc7577: None,
        boot_policy: BootPolicy::Shell,
        run_state: RunState::Running,
        last_boot_id: None,
        holder_pid: Some(1),
        exit_code: None,
        updated_at: 100,
        closed: false,
    };
    let term_b = TerminalRecord {
        id: TerminalId::new("t-beta").unwrap(),
        workspace_id: Some("ws-b".to_owned()),
        label: Some("beta-sh".to_owned()),
        cwd: "/work/beta/sub".to_owned(),
        ..term_a.clone()
    };
    let snapshot = StateSnapshot {
        seq: 3,
        boot_id: BootId::new("boot-1").unwrap(),
        spaces_version: 1,
        spaces,
        terminals: vec![term_a, term_b.clone()],
        chats: Vec::new(),
    };
    let mut model = SwitcherModel::new(snapshot, false);
    // Default selection is ws-a; pre-selecting term_b keeps ws-b and /work/beta/sub.
    assert!(model.select_target(&SessionTarget::Terminal(term_b.id)));
    assert_eq!(
        target_workspace_and_cwd(&model, true),
        (Some("ws-b".to_owned()), "/work/beta/sub".to_owned())
    );
}

#[test]
fn is_target_live_distinguishes_running_vs_exited_and_removed_sessions() {
    let running_id = TerminalId::new("t-live").unwrap();
    let exited_id = TerminalId::new("t-done").unwrap();
    let missing_id = TerminalId::new("t-gone").unwrap();
    let base = TerminalRecord {
        id: running_id.clone(),
        workspace_id: None,
        label: None,
        cwd: "/tmp".to_owned(),
        argv: Vec::new(),
        env: Vec::new(),
        cols: 80,
        rows: 24,
        title: None,
        osc7577: None,
        boot_policy: BootPolicy::Shell,
        run_state: RunState::Running,
        last_boot_id: None,
        holder_pid: Some(1),
        exit_code: None,
        updated_at: 10,
        closed: false,
    };
    let exited = TerminalRecord {
        id: exited_id.clone(),
        run_state: RunState::Exited,
        ..base.clone()
    };
    let snapshot = StateSnapshot {
        seq: 1,
        boot_id: BootId::new("boot-1").unwrap(),
        spaces_version: 0,
        spaces: Spaces::default(),
        terminals: vec![base, exited],
        chats: Vec::new(),
    };
    assert!(crate::terminal_ux::is_target_live(
        &snapshot,
        &SessionTarget::Terminal(running_id)
    ));
    assert!(!crate::terminal_ux::is_target_live(
        &snapshot,
        &SessionTarget::Terminal(exited_id)
    ));
    assert!(!crate::terminal_ux::is_target_live(
        &snapshot,
        &SessionTarget::Terminal(missing_id)
    ));
}
