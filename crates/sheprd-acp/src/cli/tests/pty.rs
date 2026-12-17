use super::*;
use sheprd_daemon::{boot::BootId, protocol::TerminalId};

#[test]
fn parses_pty_holder_with_options_and_command() {
    let parsed = parse(args(&[
        "pty-holder",
        "--id",
        "term-42",
        "--state-dir",
        "/tmp/state",
        "--socket",
        "/tmp/state/ptys/term-42.sock",
        "--scrollback",
        "/tmp/state/scrollback/term-42",
        "--boot-id",
        "boot-1",
        "--cwd",
        "/work/repo",
        "--cols",
        "120",
        "--rows",
        "40",
        "--env",
        "FOO=bar=baz",
        "--restore-banner",
        "restored after reboot",
        "--announce-ready",
        "--no-detach",
        "--restore-banner",
        "── restored after reboot ──",
        "--",
        "/bin/sh",
        "-c",
        "echo hi",
    ]))
    .unwrap();

    let Parsed::PtyHolder(opts) = parsed else {
        panic!("expected PtyHolder, got {parsed:?}");
    };
    assert!(opts.announce_ready);
    assert_eq!(opts.terminal_id, TerminalId::new("term-42").unwrap());
    assert_eq!(opts.state_dir, Some(PathBuf::from("/tmp/state")));
    assert_eq!(
        opts.socket_path,
        Some(PathBuf::from("/tmp/state/ptys/term-42.sock"))
    );
    assert_eq!(
        opts.scrollback_dir,
        Some(PathBuf::from("/tmp/state/scrollback/term-42"))
    );
    assert_eq!(opts.boot_id, Some(BootId::new("boot-1").unwrap()));
    assert_eq!(opts.cwd, Some(PathBuf::from("/work/repo")));
    assert_eq!(opts.cols, 120);
    assert_eq!(opts.rows, 40);
    assert!(!opts.detach);
    assert_eq!(
        opts.restore_banner.as_deref(),
        Some("── restored after reboot ──")
    );
    assert_eq!(opts.env, vec![("FOO".to_owned(), "bar=baz".to_owned())]);
    assert_eq!(
        opts.restore_banner.as_deref(),
        Some("restored after reboot")
    );
    assert_eq!(opts.argv, vec!["/bin/sh", "-c", "echo hi"]);
}

#[test]
fn rejects_invalid_pty_holder_arguments() {
    assert_eq!(
        parse(args(&["pty-holder"])),
        Err(Error::MissingValue("--id"))
    );
    assert_eq!(
        parse(args(&["pty-holder", "--id", "../escape"])),
        Err(Error::InvalidTerminal)
    );
    assert_eq!(
        parse(args(&["pty-holder", "--id", "ok", "--env", "NO_EQUALS"])),
        Err(Error::MissingValue("--env"))
    );
    assert_eq!(
        parse(args(&["pty-holder", "--help"])).unwrap(),
        Parsed::Help
    );
}

#[test]
fn parses_pty_exec_command() {
    let parsed = parse(args(&["pty-exec", "--", "/bin/sh", "-l"])).unwrap();
    assert_eq!(
        parsed,
        Parsed::PtyExec {
            program: OsString::from("/bin/sh"),
            args: args(&["-l"]),
        }
    );
    assert_eq!(parse(args(&["pty-exec", "--"])), Err(Error::EmptyCommand));
}

#[test]
fn parses_pty_holder_scrollback_alias_and_restore_banner() {
    let parsed = parse(args(&[
        "pty-holder",
        "--id",
        "term-revive",
        "--scrollback",
        "/tmp/sb",
        "--restore-banner",
        "── restored after reboot · /repo ──",
    ]))
    .unwrap();
    let Parsed::PtyHolder(opts) = parsed else {
        panic!("expected PtyHolder, got {parsed:?}");
    };
    assert_eq!(opts.scrollback_dir, Some(PathBuf::from("/tmp/sb")));
    assert_eq!(
        opts.restore_banner.as_deref(),
        Some("── restored after reboot · /repo ──")
    );
}
