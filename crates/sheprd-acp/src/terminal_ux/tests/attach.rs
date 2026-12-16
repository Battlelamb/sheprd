use std::{
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

use serde_json::json;
use sheprd_daemon::{
    boot::BootId,
    protocol::{Spaces, StateSnapshot},
};

use crate::terminal_ux::{
    attach_pty::{Osc52Filter, dedup_early_live_output},
    commands::resolve_path_against,
    switcher::{model::SwitcherModel, target_workspace_and_cwd},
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

    // C1 OSC 52 (`0x9d`) is also stripped.
    assert_eq!(filter.filter(b"a\x9d52;c;eA==\x9cb"), b"ab");

    // Explicit opt-in passes OSC 52 untouched.
    let mut allowed = Osc52Filter::new(true);
    let raw = b"ok\x1b]52;c;aGk=\x07!";
    assert_eq!(allowed.filter(raw), raw);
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
