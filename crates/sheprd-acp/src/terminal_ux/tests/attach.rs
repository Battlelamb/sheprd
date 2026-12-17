use std::{
    io::{BufReader, BufWriter, Cursor, Read},
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::Duration,
};

use crossbeam_channel::bounded;
use serde_json::json;
use sheprd_chat_protocol::{EndpointId, thread::ThreadId};
use sheprd_client::private_endpoint::Listener;
use sheprd_daemon::{
    boot::BootId,
    paths::DaemonPaths,
    protocol::{
        BootPolicy, ClientFrame, Event, EventKind, Op, REVISION as PROTOCOL_REVISION, Reply,
        ReplyBody, RunState, ServerFrame, Spaces, StateSnapshot, TerminalId, TerminalRecord,
        VERSION as PROTOCOL_VERSION, Welcome, read_frame, write_frame,
    },
};
use sheprd_terminal::{Emulator, MouseEncoding, MouseReporting, Size};

use crate::terminal_ux::{
    WaitCondition,
    attach_pty::{
        Osc52Filter, ShadowScreen, TERMINAL_MODE_RESET, dedup_early_live_output,
        initial_attach_replay_for_test,
    },
    commands::{resolve_path_against, sanitize_capture_lines, validate_wait_condition},
    switcher::{
        model::{
            SessionTarget, SwitcherModel, detect_git_branch, render_terminal_lines,
            sanitize_display_text,
        },
        target_workspace_and_cwd,
    },
    transport::{HostClient, NextEvent, read_stream_zero_loop},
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
fn osc52_filter_blocks_esc_splicing_and_leading_zero_bypasses() {
    let mut filter = Osc52Filter::new(false);

    // Consecutive ESC splicing attack: `\x1b\x1b]52;AAAA\x07]52;c;cHdu\x07`
    // must NEVER emit a dangling `\x1b` before `]52;c;cHdu\x07`.
    let esc_splice = filter.filter(b"\x1b\x1b]52;AAAA\x07]52;c;cHdu\x07");
    assert_eq!(esc_splice, b"]52;c;cHdu\x07");
    assert!(!esc_splice.windows(5).any(|w| w == b"\x1b]52;"));

    // Split across chunk boundaries between the two ESC bytes.
    let mut chunked = Vec::new();
    chunked.extend_from_slice(&filter.filter(b"\x1b"));
    chunked.extend_from_slice(&filter.filter(b"\x1b]52;AAAA\x07]52;c;cHdu\x07"));
    assert_eq!(chunked, b"]52;c;cHdu\x07");

    // ESC before C1 (`0x9d` / `0xc2 0x9d`) OSC 52 must also drop the held ESC.
    assert_eq!(
        filter.filter(b"\x1b\x9d52;AAAA\x07]52;c;cHdu\x07"),
        b"]52;c;cHdu\x07"
    );
    assert_eq!(
        filter.filter(b"\x1b\xc2\x9d52;AAAA\x07]52;c;cHdu\x07"),
        b"]52;c;cHdu\x07"
    );

    // Aborted OSC prefix before decoy OSC 52 (`\x1b]5` + `\x1b]52;...\x07` + `2;c;...\x07`)
    // emits CAN (`0x18`) to cancel `\x1b]5` so the outer terminal cannot splice `\x1b]52;`.
    let osc_splice = filter.filter(b"\x1b]5\x1b]52;AAAA\x072;c;cHdu\x07");
    assert_eq!(osc_splice, b"\x1b]5\x182;c;cHdu\x07");

    // Leading-zero, overflowing (2^32 + 52, 2^64 + 52), trailing-space (`52 ;`),
    // and leading-space/plus (` 52;`, `+52;`) OSC 52 forms are all stripped.
    assert_eq!(filter.filter(b"a\x1b]052;c;cHdu\x07b"), b"ab");
    assert_eq!(
        filter.filter(b"a\x1b]0000000000000000000000000000000000000052;c;cHdu\x1b\\b"),
        b"ab"
    );
    assert_eq!(filter.filter(b"a\x1b]4294967348;c;cHdu\x07b"), b"ab");
    assert_eq!(
        filter.filter(b"a\x1b]18446744073709551668;c;cHdu\x07b"),
        b"ab"
    );
    assert_eq!(filter.filter(b"a\x1b]52 ;c;cHdu\x07b"), b"ab");
    assert_eq!(filter.filter(b"a\x1b] 52;c;cHdu\x07b"), b"ab");
    assert_eq!(filter.filter(b"a\x1b]+52;c;cHdu\x07b"), b"ab");
    assert_eq!(filter.filter(b"a\xc2\x9d052;c;cHdu\x07b"), b"ab");

    // Legitimate parameterless ST-terminated OSC (e.g. OSC 104 reset) and OSC 0/7 pass untouched.
    assert_eq!(filter.filter(b"\x1b]104\x1b\\ok"), b"\x1b]104\x1b\\ok");
    assert_eq!(
        filter.filter(b"\x1b]0;title\x07\x1b]07;file:///tmp\x07"),
        b"\x1b]0;title\x07\x1b]07;file:///tmp\x07"
    );

    // VT500 C0/DEL interleaving inside Escape and OscString (`\x1b\x00]52;...`,
    // `\x1b\x7f]52;...`, `\x1b]5\x002;...`, `\x1b]5\x7f2;...`, `\x1b\x07]52;...`)
    // and every splicing attack must never produce a clipboard write in a real
    // VT500 parser (tested both whole and byte-by-byte).
    let adversarial_payloads: &[&[u8]] = &[
        b"\x1b\x1b]52;AAAA\x07]52;c;cHdu\x07",
        b"\x1b\x9d52;AAAA\x07]52;c;cHdu\x07",
        b"\x1b\xc2\x9d52;AAAA\x07]52;c;cHdu\x07",
        b"\x1b]5\x1b]52;AAAA\x072;c;cHdu\x07",
        b"\x1b]\x1b]52;AAAA\x0752;c;cHdu\x07",
        b"\x1b]052;c;cHdu\x07",
        b"\x1b]00000052;c;cHdu\x1b\\",
        b"\x1b\x00]52;c;cHdu\x07",
        b"\x1b\x7f]52;c;cHdu\x07",
        b"\x1b\x07]52;c;cHdu\x07",
        b"\x1b\x00\x1b]52;AAAA\x07]52;c;cHdu\x07",
        b"\x1b]5\x002;c;cHdu\x07",
        b"\x1b]5\x7f2;c;cHdu\x07",
        b"\x1b]52\x00;c;cHdu\x07",
        b"\xc2\x9d052;c;cHdu\x07",
        b"\x9d5\x002;c;cHdu\x9c",
    ];
    for payload in adversarial_payloads {
        for byte_by_byte in [false, true] {
            let mut f = Osc52Filter::new(false);
            let mut filtered = Vec::new();
            if byte_by_byte {
                for b in *payload {
                    filtered.extend_from_slice(&f.filter(&[*b]));
                }
            } else {
                filtered = f.filter(payload);
            }
            let mut emu = Emulator::new(Size::new(40, 10).unwrap(), 0).without_images();
            emu.feed(&filtered);
            let clipboard_events: Vec<_> = emu
                .take_events()
                .into_iter()
                .filter(|ev| matches!(ev, sheprd_terminal::Event::Clipboard(_)))
                .collect();
            assert!(
                clipboard_events.is_empty(),
                "OSC 52 bypassed filter (byte_by_byte={byte_by_byte}) for payload {payload:?}, filtered={filtered:?}"
            );
        }
    }
}

#[test]
fn shadow_screen_restore_does_not_push_unmatched_kitty_keyboard_stack_entry() {
    let mut outer = Emulator::new(Size::new(40, 10).unwrap(), 0).without_images();
    let mut shadow = ShadowScreen::new(40, 10);

    // Fullscreen app enters alt screen and pushes kitty keyboard mode flags = 1.
    let app_enter = b"\x1b[?1049h\x1b[>1uhello";
    outer.feed(app_enter);
    shadow.feed(app_enter);
    assert_eq!(outer.modes().kitty_keyboard, 1);

    // Repeat copy-mode open/close twice: restore must keep flags = 1 without
    // pushing extra entries onto the kitty keyboard stack.
    for _ in 0..2 {
        let restore = shadow.render_restore_sequence();
        assert!(
            !std::str::from_utf8(&restore).unwrap().contains("\x1b[>"),
            "restore must use `CSI = flags ; 1 u` instead of pushing with `CSI >`"
        );
        outer.feed(&restore);
        assert_eq!(outer.modes().kitty_keyboard, 1);
    }

    // When the app later pops its single original push (`CSI < u`) and leaves
    // alt screen, enhanced keyboard mode must return cleanly to 0!
    outer.feed(b"\x1b[<u\x1b[?1049l");
    assert_eq!(outer.modes().kitty_keyboard, 0);
}

#[test]
fn initial_fullscreen_attach_replay_preserves_saved_kitty_graphics() {
    let kitty_img = b"\x1b_Ga=T,f=24,s=1,v=1;////\x1b\\";
    let mut raw = Vec::new();
    raw.extend_from_slice(b"\x1b[?1049h");
    raw.extend_from_slice(kitty_img);
    raw.extend_from_slice(b"Image viewer");
    let sanitized = sheprd_daemon::scrollback::sanitize_replay(&raw);

    let (replay, was_alt) = initial_attach_replay_for_test(&sanitized, b"", 80, 24);
    assert!(was_alt);
    assert!(
        replay.windows(kitty_img.len()).any(|w| w == kitty_img),
        "fullscreen initial attach must preserve saved kitty graphics APC sequences"
    );
    assert!(
        !replay
            .windows(sheprd_daemon::scrollback::REPLAY_RESET_SUFFIX.len())
            .any(|w| w == sheprd_daemon::scrollback::REPLAY_RESET_SUFFIX),
        "fullscreen initial attach must omit the trailing `?1049l` replay reset suffix"
    );
}

#[test]
fn render_terminal_lines_shows_active_fullscreen_alt_screen_text() {
    let raw = b"OLD PRIMARY SHELL\r\n\x1b[?1049h\x1b[2J\x1b[HVIM ACTIVE SCREEN";
    // Works both on raw ring-log bytes and on `CaptureTerminal` bytes that
    // already carry `REPLAY_RESET_SUFFIX`.
    let already_sanitized = sheprd_daemon::scrollback::sanitize_replay(raw);
    for input in [raw.as_slice(), already_sanitized.as_slice()] {
        let lines = render_terminal_lines(input, 80, 24, None);
        let joined = lines.join("\n");
        assert!(
            joined.contains("VIM ACTIVE SCREEN"),
            "fullscreen capture/preview must show active alt-screen content, got: {joined:?}"
        );
        assert!(
            !joined.contains("OLD PRIMARY SHELL"),
            "fullscreen capture/preview must not revert to underlying primary screen, got: {joined:?}"
        );
    }

    // Tall (>40-row) fullscreen terminals preserve rows below line 40 without clamping/overwriting.
    let tall_raw = b"\x1b[?1049h\x1b[2J\x1b[40;1HROW_FORTY\x1b[58;1HROW_FIFTY_EIGHT";
    let tall_lines = render_terminal_lines(tall_raw, 100, 60, None);
    let tall_joined = tall_lines.join("\n");
    assert!(
        tall_joined.contains("ROW_FORTY") && tall_joined.contains("ROW_FIFTY_EIGHT"),
        "tall 60-row capture must keep both row 40 and row 58 intact, got: {tall_joined:?}"
    );
}

#[test]
fn sanitize_capture_lines_strips_osc52_and_terminal_escapes_from_chat_capture() {
    let lines = vec![
        "agent: safe \x1b]52;c;cHdu\x07text".to_owned(),
        "line \x1b[31mred\x1b[0m\u{009d}52;c;cHdu\u{009c} ok".to_owned(),
    ];
    let safe = sanitize_capture_lines(&lines);
    assert_eq!(safe, "agent: safe text\nline red ok");
    assert!(!safe.contains('\x1b'));
    assert!(!safe.contains('\u{009d}'));
}

#[test]
fn detect_git_branch_handles_multibyte_utf8_head_without_panicking() {
    let temp = tempfile::tempdir().unwrap();
    let git_dir = temp.path().join(".git");
    std::fs::create_dir_all(&git_dir).unwrap();
    // 8 bytes where byte index 7 falls inside the third `é` (UTF-8 `c3 a9`).
    std::fs::write(git_dir.join("HEAD"), "abééé\n").unwrap();
    assert_eq!(detect_git_branch(temp.path()), None);

    // 7+ multi-byte scalar values also slice safely without panicking.
    std::fs::write(git_dir.join("HEAD"), "abéééééé\n").unwrap();
    assert_eq!(detect_git_branch(temp.path()), Some("abééééé".to_owned()));
}

#[test]
fn shadow_screen_rebuilds_idle_fullscreen_alt_screen_cells_cursor_and_modes() {
    let mut shadow = ShadowScreen::new(40, 10);
    assert!(!shadow.is_alt_screen());

    // Simulate a fullscreen app (`vim`/`less`) entering alt screen, enabling
    // SGR mouse + bracketed paste, drawing colored text, and parking the cursor.
    shadow.feed(b"\x1b[?1049h\x1b[?1000h\x1b[?1006h\x1b[?2004h\x1b[2;3H\x1b[38;2;10;20;30mVIM BUFFER\x1b[4;7H");
    assert!(shadow.is_alt_screen());

    // Simulate returning from local copy mode (`ratatui::restore()` wiped and
    // left the alt screen) by feeding the restore sequence into a fresh blank emulator.
    let restore = shadow.render_restore_sequence();
    let mut outer = Emulator::new(Size::new(40, 10).unwrap(), 0).without_images();
    outer.feed(&restore);

    let modes = outer.modes();
    assert!(modes.alt_screen);
    assert_eq!(modes.mouse, MouseReporting::Click);
    assert_eq!(modes.mouse_encoding, MouseEncoding::Sgr);
    assert!(modes.bracketed_paste);
    assert!(outer.text().contains("VIM BUFFER"));
    let cursor = outer.frame().cursor.expect("cursor should be visible");
    assert_eq!((cursor.x, cursor.y), (6, 3)); // 1-based `\x1b[4;7H` -> 0-based (col 6, row 3)

    // Leaving alt screen flips back to primary mode cleanly.
    shadow.feed(b"\x1b[?1049lprompt$ ");
    assert!(!shadow.is_alt_screen());

    // Stripping `REPLAY_RESET_SUFFIX` preserves alt-screen detection on initial attach.
    let sanitized = sheprd_daemon::scrollback::sanitize_replay(b"\x1b[?1049hvim buffer");
    let body = sanitized
        .strip_suffix(sheprd_daemon::scrollback::REPLAY_RESET_SUFFIX)
        .unwrap_or(&sanitized);
    shadow.feed(body);
    assert!(shadow.is_alt_screen());
}

#[test]
fn read_stream_zero_loop_flags_overflow_when_event_queue_fills() {
    let mut wire = Vec::new();
    for seq in 1..=4 {
        let ev = ServerFrame::Event(Event {
            seq,
            kind: EventKind::TerminalRemoved {
                id: TerminalId::new(format!("t-{seq}")).unwrap(),
            },
        });
        write_frame(&mut wire, &ev).unwrap();
    }
    let reader: Box<dyn Read + Send> = Box::new(Cursor::new(wire));
    let (reply_tx, _reply_rx) = bounded(4);
    // Tiny capacity of 1 forces overflow on the remaining 3 events.
    let (event_tx, _event_rx) = bounded(1);
    let dropped = Arc::new(AtomicBool::new(false));

    read_stream_zero_loop(
        BufReader::new(reader),
        reply_tx,
        event_tx,
        Arc::clone(&dropped),
    );
    assert!(
        dropped.load(Ordering::Acquire),
        "queue overflow must set events_dropped so waits trigger a ListState resync"
    );
}

#[test]
fn reconnect_with_backoff_recovers_when_server_rejects_expired_cursor() {
    #[cfg(unix)]
    let base_tmp = Path::new("/tmp");
    #[cfg(not(unix))]
    let base_tmp = std::env::temp_dir();
    let temp = tempfile::Builder::new()
        .prefix("s-cur-")
        .tempdir_in(base_tmp)
        .unwrap();
    let paths = DaemonPaths::from_root(temp.path().join("d"));
    paths.ensure_layout().unwrap();
    let socket = paths.daemon_socket_path().unwrap();
    let listener = Listener::bind(&socket).unwrap();

    let saw_cursor_rejection = Arc::new(AtomicBool::new(false));
    let saw_cursor_fallback = Arc::new(AtomicBool::new(false));
    let stop_server = Arc::new(AtomicBool::new(false));
    let rejected_ref = Arc::clone(&saw_cursor_rejection);
    let fallback_ref = Arc::clone(&saw_cursor_fallback);
    let stop_ref = Arc::clone(&stop_server);
    let socket_for_wake = socket.clone();

    let server = thread::spawn(move || {
        let boot_id = BootId::new("boot-cursor-test").unwrap();
        let mut connected_count = 0usize;
        while !stop_ref.load(Ordering::Acquire) {
            let Ok(conn) = listener.accept() else {
                break;
            };
            if stop_ref.load(Ordering::Acquire) {
                break;
            }
            let Ok((reader, writer, _closer)) = conn.split() else {
                continue;
            };
            let mut reader = BufReader::new(reader);
            let mut writer = BufWriter::new(writer);
            let Ok(Some(ClientFrame::Hello(hello))) = read_frame::<_, ClientFrame>(&mut reader)
            else {
                continue;
            };
            if hello.after_seq.is_some() {
                assert_eq!(hello.after_seq, Some(999_999));
                rejected_ref.store(true, Ordering::Release);
                // Reject expired cursor by closing before Welcome (exact daemon behavior).
                continue;
            }
            connected_count += 1;
            let welcome = ServerFrame::Welcome(Welcome {
                version: PROTOCOL_VERSION,
                revision: PROTOCOL_REVISION,
                boot_id: boot_id.clone(),
                daemon_version: "test".to_owned(),
                seq: if connected_count == 1 { 10 } else { 42 },
            });
            let _ = write_frame(&mut writer, &welcome);
            if rejected_ref.load(Ordering::Acquire) {
                // Answer Ping from `ensure_running`, or recognize the cursorless
                // reconnect that keeps the stream open without sending Ping.
                let _ = reader
                    .get_mut()
                    .set_timeout(Some(Duration::from_millis(50)));
                match read_frame::<_, ClientFrame>(&mut reader) {
                    Ok(Some(ClientFrame::Request(req))) if matches!(req.op, Op::Ping) => {
                        let _ = write_frame(
                            &mut writer,
                            &ServerFrame::Reply(Reply {
                                id: req.id,
                                seq: 42,
                                result: Ok(ReplyBody::Pong),
                            }),
                        );
                    }
                    _ => {
                        fallback_ref.store(true, Ordering::Release);
                        let _ = reader.get_mut().set_timeout(None);
                        let _ = read_frame::<_, ClientFrame>(&mut reader);
                    }
                }
            } else {
                // Answer any Ping during initial setup.
                let _ = reader
                    .get_mut()
                    .set_timeout(Some(Duration::from_millis(20)));
                if let Ok(Some(ClientFrame::Request(req))) =
                    read_frame::<_, ClientFrame>(&mut reader)
                    && matches!(req.op, Op::Ping)
                {
                    let _ = write_frame(
                        &mut writer,
                        &ServerFrame::Reply(Reply {
                            id: req.id,
                            seq: 10,
                            result: Ok(ReplyBody::Pong),
                        }),
                    );
                }
            }
        }
    });

    let mut host = HostClient::connect_local_existing_socket_for_test(paths).unwrap();
    host.set_last_seq_for_test(999_999);
    // Reconnect tries `Some(999_999)`, observes rejection before Welcome, and
    // immediately falls back to `after_seq: None`!
    host.reconnect_with_backoff()
        .expect("reconnect must recover from expired cursor by retrying without cursor");
    assert!(saw_cursor_rejection.load(Ordering::Acquire));
    // Next poll must signal `Reconnected` so callers fetch a fresh `ListState`.
    assert_eq!(
        host.next_event(Duration::from_millis(50)).unwrap(),
        NextEvent::Reconnected
    );
    drop(host);
    stop_server.store(true, Ordering::Release);
    let _ = sheprd_client::private_endpoint::Connection::connect(
        &socket_for_wake,
        Duration::from_millis(50),
    );
    let _ = server.join();
    assert!(saw_cursor_fallback.load(Ordering::Acquire));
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
        labels: std::collections::BTreeMap::new(),
        cwd: "/work/alpha".to_owned(),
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
        labels: std::collections::BTreeMap::new(),
        cwd: "/tmp".to_owned(),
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
