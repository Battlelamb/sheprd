use std::ffi::OsString;

use crate::pty::host::{
    DEFAULT_COLS, DEFAULT_ROWS, default_unix_login_shell, default_windows_shell,
    generate_osc7577_token, normalize_dimensions, osc7577_token_is_valid, resolve_osc7577_token,
};

#[test]
fn osc7577_tokens_are_valid_unique_and_validated() {
    let a = generate_osc7577_token();
    let b = generate_osc7577_token();
    assert_ne!(a, b);
    assert!(osc7577_token_is_valid(&a));
    assert!(osc7577_token_is_valid(&b));
    assert!(!osc7577_token_is_valid("short"));
    assert!(!osc7577_token_is_valid("has spaces in token 0123456789"));

    assert_eq!(resolve_osc7577_token(Some(a.clone())), a);
    let fallback = resolve_osc7577_token(Some("bad".to_owned()));
    assert!(osc7577_token_is_valid(&fallback));
    assert_ne!(fallback, "bad");
}

#[test]
fn dimension_and_shell_defaults_are_well_behaved() {
    assert_eq!(normalize_dimensions(0, 0), (DEFAULT_COLS, DEFAULT_ROWS));
    assert_eq!(normalize_dimensions(132, 43), (132, 43));

    assert_eq!(
        default_unix_login_shell(Some(OsString::from("/bin/zsh"))),
        vec!["/bin/zsh", "-l"]
    );
    assert_eq!(
        default_unix_login_shell(Some(OsString::from("/bin/sh"))),
        vec!["/bin/sh"]
    );
    assert_eq!(default_unix_login_shell(None), vec!["/bin/sh"]);
    assert_eq!(default_windows_shell(None), vec!["cmd.exe"]);
    assert_eq!(
        default_windows_shell(Some(OsString::from(r"C:\Windows\System32\cmd.exe"))),
        vec![r"C:\Windows\System32\cmd.exe"]
    );
}

#[cfg(unix)]
#[test]
fn unix_pty_spawns_echoes_resizes_and_injects_osc7577_token() {
    use std::{
        io::Read,
        time::{Duration, Instant},
    };

    use crate::pty::host::{PtySpawnConfig, spawn};

    let tmp = tempfile::tempdir().unwrap();
    let mut host = spawn(PtySpawnConfig {
        // Without `session_helper` (inside the unit-test binary), pass `+m -s`
        // so POSIX `/bin/sh` disables job control instead of stopping with
        // SIGTTIN on the test runner's controlling terminal. Interactive shells
        // with full `setsid` + `TIOCSCTTY` are tested in `tests/pty_holder.rs`.
        argv: vec!["/bin/sh".to_owned(), "+m".to_owned(), "-s".to_owned()],
        cols: 90,
        cwd: tmp.path().to_path_buf(),
        env: vec![("CUSTOM_TEST_VAR".to_owned(), "hello_pty".to_owned())],
        rows: 30,
        ..PtySpawnConfig::default()
    })
    .unwrap();

    let token = host.osc7577_token().to_owned();
    assert!(osc7577_token_is_valid(&token));
    assert!(host.pid() > 0);
    assert!(host.foreground_process().is_some());

    let mut reader = host.try_clone_reader().unwrap();
    let (tx, rx) = crossbeam_channel::unbounded::<Vec<u8>>();
    let reader_thread = std::thread::spawn(move || {
        let mut buf = [0u8; 4096];
        loop {
            match reader.read(&mut buf) {
                Ok(0) | Err(_) => break,
                Ok(n) => {
                    let _ = tx.send(buf[..n].to_vec());
                }
            }
        }
    });

    host.resize(111, 37, 0, 0).unwrap();
    host.write_input(
        b"printf 'VAR=%s TOK=%s SIZE=' \"$CUSTOM_TEST_VAR\" \"$OSC7577_TOKEN\"; stty size; exit 7\n",
    )
    .unwrap();

    let mut collected = Vec::new();
    let deadline = Instant::now() + Duration::from_secs(5);
    let expected_prefix = format!("VAR=hello_pty TOK={token} SIZE=37 111");
    while Instant::now() < deadline {
        if let Ok(chunk) = rx.recv_timeout(Duration::from_millis(100)) {
            collected.extend_from_slice(&chunk);
            let text = String::from_utf8_lossy(&collected);
            if text.contains(&expected_prefix) {
                break;
            }
        }
    }
    let text = String::from_utf8_lossy(&collected);
    assert!(
        text.contains(&expected_prefix),
        "expected `{expected_prefix}` in PTY output, got:\n{text}"
    );

    let exit_deadline = Instant::now() + Duration::from_secs(5);
    let exit = loop {
        if let Some(status) = host.try_wait_exit().unwrap() {
            break status;
        }
        assert!(Instant::now() < exit_deadline, "PTY child did not exit");
        std::thread::sleep(Duration::from_millis(20));
    };
    assert_eq!(exit.code, Some(7));
    drop(host);
    let _ = reader_thread.join();
}
