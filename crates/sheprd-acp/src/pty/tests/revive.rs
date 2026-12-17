use std::path::PathBuf;

use sheprd_daemon::{
    protocol::{BootPolicy, ResumeCommand, RunState, TerminalId, TerminalRecord},
    scrollback::{REPLAY_RESET_SUFFIX, RingLog},
};

use crate::pty::revive::{
    RevivalStrategy, build_revival_plan, prepare_revived_scrollback_with_segment_size,
};

fn sample_record() -> TerminalRecord {
    TerminalRecord {
        id: TerminalId::new("term-1").unwrap(),
        workspace_id: Some("ws-1".to_owned()),
        label: Some("dev".to_owned()),
        labels: Default::default(),
        cwd: "/work/app".to_owned(),
        argv: vec!["npm".to_owned(), "run".to_owned(), "dev".to_owned()],
        env: vec![("NODE_ENV".to_owned(), "development".to_owned())],
        cols: 120,
        rows: 40,
        title: Some("dev server".to_owned()),
        foreground: None,
        reporter: None,
        osc7577: None,
        boot_policy: BootPolicy::Shell,
        run_state: RunState::Running,
        last_boot_id: Some(sheprd_daemon::boot::BootId::new("old-boot").unwrap()),
        holder_pid: Some(1234),
        exit_code: None,
        updated_at: 1000,
        closed: false,
    }
}

#[test]
fn osc7577_takes_priority_over_all_boot_policies() {
    let mut record = sample_record();
    record.boot_policy = BootPolicy::Confirm;
    record.osc7577 = Some(ResumeCommand {
        argv: vec![
            "/usr/local/bin/sheprd-acp".to_owned(),
            "--resume".to_owned(),
            "sess-123".to_owned(),
        ],
        cwd: Some("/work/app/sub".to_owned()),
        pid: 99,
        time: 500,
    });

    let shell = vec!["/bin/zsh".to_owned(), "-l".to_owned()];
    let plan = build_revival_plan(&record, true, &shell);

    assert_eq!(plan.strategy, RevivalStrategy::Osc7577Resume);
    assert_eq!(
        plan.argv,
        vec!["/usr/local/bin/sheprd-acp", "--resume", "sess-123"]
    );
    assert_eq!(plan.cwd, PathBuf::from("/work/app/sub"));
    assert!(
        plan.banner
            .as_deref()
            .is_some_and(|b| b.contains("── restored after reboot · /work/app/sub ──"))
    );
}

#[test]
fn auto_restart_policy_relaunches_saved_argv() {
    let mut record = sample_record();
    record.boot_policy = BootPolicy::AutoRestart;

    let shell = vec!["/bin/bash".to_owned(), "-l".to_owned()];
    let plan = build_revival_plan(&record, false, &shell);

    assert_eq!(plan.strategy, RevivalStrategy::AutoRestart);
    assert_eq!(plan.argv, vec!["npm", "run", "dev"]);
    assert_eq!(plan.cwd, PathBuf::from("/work/app"));
    assert!(plan.banner.is_none());
}

#[test]
fn confirm_policy_opens_login_shell_with_previous_command_banner() {
    let mut record = sample_record();
    record.boot_policy = BootPolicy::Confirm;

    let shell = vec!["/bin/bash".to_owned(), "-l".to_owned()];
    let plan = build_revival_plan(&record, true, &shell);

    assert_eq!(plan.strategy, RevivalStrategy::Confirm);
    assert_eq!(plan.argv, shell);
    assert_eq!(plan.cwd, PathBuf::from("/work/app"));
    let banner = plan.banner.as_deref().unwrap();
    assert!(banner.contains("── restored after reboot · /work/app ──"));
    assert!(banner.contains("previous command: npm run dev"));
}

#[test]
fn shell_policy_opens_login_shell_with_restore_divider_and_strips_control_chars() {
    let mut record = sample_record();
    record.boot_policy = BootPolicy::Shell;
    record.cwd = "/work/\x1b[31mapp".to_owned();

    let shell = vec!["/bin/sh".to_owned()];
    let plan = build_revival_plan(&record, true, &shell);

    assert_eq!(plan.strategy, RevivalStrategy::Shell);
    assert_eq!(plan.argv, shell);
    let banner = plan.banner.as_deref().unwrap();
    assert!(banner.contains("── restored after reboot · /work/[31mapp ──"));
    // Verify no raw ESC came from the cwd value itself (only our dim SGR framing).
    assert!(!banner.contains("/work/\x1b"));
}

#[test]
fn prepare_revived_scrollback_sanitizes_prior_history_and_appends_divider() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("scrollback");

    {
        let mut ring = RingLog::open_with_segment_size(&dir, 4096).unwrap();
        ring.append(b"before reboot\r\n\x1b[?1049h\x1b[c\x1b[6n\x1b]10;?\x07fullscreen")
            .unwrap();
        ring.flush().unwrap();
    }

    let record = sample_record();
    let plan = build_revival_plan(&record, true, &["/bin/sh".to_owned()]);
    let seq = prepare_revived_scrollback_with_segment_size(&dir, &plan, 4096).unwrap();
    assert!(seq > 0);

    let reopened = RingLog::open_with_segment_size(&dir, 4096).unwrap();
    let bytes = reopened.read_all().unwrap();
    let text = String::from_utf8_lossy(&bytes);

    assert!(text.contains("before reboot"));
    assert!(text.contains("fullscreen"));
    // Device queries must be stripped.
    assert!(!bytes.windows(3).any(|w| w == b"\x1b[c"));
    assert!(!bytes.windows(4).any(|w| w == b"\x1b[6n"));
    assert!(!bytes.windows(7).any(|w| w == b"\x1b]10;?\x07"));
    // Reset trailer must precede the restore divider.
    let reset_pos = bytes
        .windows(REPLAY_RESET_SUFFIX.len())
        .position(|w| w == REPLAY_RESET_SUFFIX)
        .expect("reset suffix present");
    let divider = "── restored after reboot · /work/app ──".as_bytes();
    let divider_pos = bytes
        .windows(divider.len())
        .position(|w| w == divider)
        .expect("divider present");
    assert!(reset_pos < divider_pos);
}

#[test]
fn prepare_revived_scrollback_handles_multi_segment_rotation_and_preserves_history_on_error() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("scrollback");

    // Force multiple rotations so both `a.log` and `b.log` exist with high generations.
    {
        let mut ring = RingLog::open_with_segment_size(&dir, 64).unwrap();
        for idx in 0..8 {
            ring.append(format!("line-{idx:02}-payload\r\n").as_bytes())
                .unwrap();
        }
        ring.flush().unwrap();
    }
    assert!(dir.join("a.log").exists());
    assert!(dir.join("b.log").exists());
    let before = RingLog::open_with_segment_size(&dir, 64)
        .unwrap()
        .read_all()
        .unwrap();

    // A failing revival (`segment_bytes == 0`) must leave saved history untouched.
    let record = sample_record();
    let plan = build_revival_plan(&record, true, &["/bin/sh".to_owned()]);
    assert!(prepare_revived_scrollback_with_segment_size(&dir, &plan, 0).is_err());
    let after_err = RingLog::open_with_segment_size(&dir, 64)
        .unwrap()
        .read_all()
        .unwrap();
    assert_eq!(before, after_err);

    // Succeeding revival with a larger segment replaces rotated multi-segment history cleanly.
    prepare_revived_scrollback_with_segment_size(&dir, &plan, 4096).unwrap();
    assert!(dir.join("a.log").exists());
    assert!(!dir.join("b.log").exists());
    let revived = RingLog::open_with_segment_size(&dir, 4096)
        .unwrap()
        .read_all()
        .unwrap();
    let text = String::from_utf8_lossy(&revived);
    assert!(text.contains("line-07-payload"));
    assert!(text.contains("── restored after reboot · /work/app ──"));
}
