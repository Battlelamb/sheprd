use super::*;

#[test]
fn unix_daemon_dir_prefers_xdg_state_home_then_home() {
    let xdg = daemon_dir_unix(|name| match name {
        "XDG_STATE_HOME" => Some(OsString::from("/var/state/alice")),
        "HOME" => Some(OsString::from("/home/alice")),
        _ => None,
    })
    .unwrap();
    assert_eq!(xdg, PathBuf::from("/var/state/alice/sheprd/daemon"));

    let fallback = daemon_dir_unix(|name| match name {
        "XDG_STATE_HOME" => Some(OsString::new()),
        "HOME" => Some(OsString::from("/home/alice")),
        _ => None,
    })
    .unwrap();
    assert_eq!(
        fallback,
        PathBuf::from("/home/alice/.local/state/sheprd/daemon")
    );

    let missing = daemon_dir_unix(|_| None);
    assert!(matches!(missing, Err(Error::StateDirUnavailable)));
}

#[test]
fn windows_daemon_dir_uses_localappdata() {
    let dir = daemon_dir_windows(|name| match name {
        "LOCALAPPDATA" => Some(OsString::from(r"C:\Users\alice\AppData\Local")),
        _ => None,
    })
    .unwrap();
    assert_eq!(
        dir,
        PathBuf::from(r"C:\Users\alice\AppData\Local")
            .join("sheprd")
            .join("daemon")
    );

    assert!(matches!(
        daemon_dir_windows(|_| None),
        Err(Error::StateDirUnavailable)
    ));
}

#[test]
fn layout_paths_match_spec() {
    let root = Path::new("/tmp/sheprd-test-state");
    let paths = DaemonPaths::from_root(root);
    let term_id = TerminalId::new("term-01_a").unwrap();

    assert_eq!(paths.db_path(), root.join("state.db"));
    assert_eq!(paths.lock_path(), root.join("daemon.lock"));
    assert_eq!(paths.info_path(), root.join("daemon.json"));
    assert_eq!(
        daemon_socket_path_unix(root).unwrap(),
        root.join("daemon.sock")
    );
    assert_eq!(
        pty_socket_path_unix(root, term_id.as_str()).unwrap(),
        root.join("ptys").join("term-01_a.sock")
    );
    assert_eq!(
        paths.scrollback_dir(&term_id).unwrap(),
        root.join("scrollback").join("term-01_a")
    );
}

#[test]
fn windows_pipes_isolate_users_and_state_roots() {
    let root_a = Path::new(r"C:\Users\alice\AppData\Local\sheprd\daemon");
    let root_a_alt = Path::new("c:/users/alice/appdata/local/sheprd/daemon/");
    let root_b = Path::new(r"C:\Users\alice\AppData\Local\sheprd\sandbox");

    let sid_alice = "S-1-5-21-1001";
    let sid_bob = "S-1-5-21-1002";

    // Equivalent path spellings map to the exact same pipe name.
    let daemon_a1 = daemon_socket_path_windows(root_a, sid_alice);
    let daemon_a2 = daemon_socket_path_windows(root_a_alt, sid_alice);
    assert_eq!(daemon_a1, daemon_a2);
    assert!(
        daemon_a1
            .to_string_lossy()
            .starts_with(r"\\.\pipe\sheprd-daemon-S-1-5-21-1001-")
    );

    // Different users and different state roots never share a pipe.
    let daemon_bob = daemon_socket_path_windows(root_a, sid_bob);
    let daemon_sandbox = daemon_socket_path_windows(root_b, sid_alice);
    assert_ne!(daemon_a1, daemon_bob);
    assert_ne!(daemon_a1, daemon_sandbox);

    // Same isolation applies to PTY holder pipes.
    let pty_alice = pty_socket_path_windows(root_a, sid_alice, "term-1");
    let pty_alice_alt = pty_socket_path_windows(root_a_alt, sid_alice, "term-1");
    let pty_bob = pty_socket_path_windows(root_a, sid_bob, "term-1");
    let pty_sandbox = pty_socket_path_windows(root_b, sid_alice, "term-1");
    assert_eq!(pty_alice, pty_alice_alt);
    assert_ne!(pty_alice, pty_bob);
    assert_ne!(pty_alice, pty_sandbox);
    assert!(pty_alice.to_string_lossy().ends_with("-term-1"));
}

#[test]
fn windows_pipe_names_canonicalize_relative_verbatim_and_unc_paths() {
    let cwd = Some(r"C:\Users\Alice\work");
    let expected = r"c:\users\alice\work\state";
    for spelling in [
        r".\state",
        "state",
        r".\nested\..\state\",
        r"..\work\state",
        r"C:state",
        r"\Users\Alice\work\state",
        r"C:\Users\Alice\work\state",
        "c:/users/alice/work/state/",
        r"\\?\C:\Users\Alice\work\.\nested\..\state",
    ] {
        assert_eq!(
            normalize_windows_root_key_with(spelling, cwd),
            expected,
            "spelling `{spelling}` failed to normalize"
        );
    }

    let unc_expected = r"\\server\share\state";
    for spelling in [
        r"\\server\share\state",
        r"\\SERVER\SHARE\a\..\state\",
        r"\\?\UNC\server\share\state/",
        "//server/share/./state",
    ] {
        assert_eq!(
            normalize_windows_root_key_with(spelling, cwd),
            unc_expected,
            "UNC spelling `{spelling}` failed to normalize"
        );
    }
}

#[test]
fn windows_pipe_names_match_across_relative_absolute_and_creation() {
    let sid = "S-1-5-21-1001";
    let tmp = tempfile::tempdir().unwrap();
    let state_dir = tmp.path().join("state");
    let dotted = tmp.path().join("sub").join("..").join("state");

    // Before `state` exists, dotted and direct paths must map to the exact same pipes.
    let daemon_before = daemon_socket_path_windows(&dotted, sid);
    let pty_before = pty_socket_path_windows(&dotted, sid, "term-1");

    fs::create_dir(&state_dir).unwrap();

    // After `state` exists (where `canonicalize` resolves the leaf too), pipes must match.
    assert_eq!(daemon_before, daemon_socket_path_windows(&state_dir, sid));
    assert_eq!(
        pty_before,
        pty_socket_path_windows(&state_dir, sid, "term-1")
    );

    // Relative path anchored at current working directory matches the absolute path.
    let cwd = std::env::current_dir().unwrap();
    let rel = Path::new("sheprd-relative-state-check");
    let abs = cwd.join(rel);
    assert_eq!(
        daemon_socket_path_windows(rel, sid),
        daemon_socket_path_windows(&abs, sid)
    );
    assert_eq!(
        pty_socket_path_windows(rel, sid, "term-1"),
        pty_socket_path_windows(&abs, sid, "term-1")
    );
}

#[test]
fn unix_socket_paths_respect_sun_path_limits_for_max_length_ids() {
    let root = Path::new("/home/alice/.local/state/sheprd/daemon");
    let long_a = "a".repeat(MAX_PATH_ID_LEN);
    let long_b = format!("{}b", "a".repeat(MAX_PATH_ID_LEN - 1));

    let sock_a = pty_socket_path_unix(root, &long_a).unwrap();
    let sock_b = pty_socket_path_unix(root, &long_b).unwrap();
    assert!(unix_path_byte_len(&sock_a) <= MAX_UNIX_SOCKET_PATH_BYTES);
    assert!(unix_path_byte_len(&sock_b) <= MAX_UNIX_SOCKET_PATH_BYTES);
    assert_eq!(sock_a, pty_socket_path_unix(root, &long_a).unwrap());
    assert_ne!(sock_a, sock_b);
    // Compact hashed names use the `@` prefix, which `validate_path_id` rejects.
    let file_name = sock_a.file_name().unwrap().to_str().unwrap();
    assert!(file_name.starts_with('@'));
    assert!(file_name.ends_with(".sock"));

    // A state root so deep that even compact socket paths exceed sun_path is rejected.
    let too_deep = PathBuf::from(format!("/{}", "nested/".repeat(16)));
    assert!(matches!(
        daemon_socket_path_unix(&too_deep),
        Err(Error::SocketPathTooLong { .. })
    ));
    assert!(matches!(
        pty_socket_path_unix(&too_deep, "t1"),
        Err(Error::SocketPathTooLong { .. })
    ));
}

#[cfg(unix)]
#[test]
fn unix_pty_socket_for_64_byte_id_actually_binds() {
    // Anchor under `/tmp` rather than `TMPDIR` because macOS's default
    // `/var/folders/...` temporary path is already ~60 bytes long.
    let tmp = tempfile::Builder::new()
        .prefix("sd")
        .tempdir_in("/tmp")
        .unwrap();
    // Choose a root length (~38 bytes) where the direct 64-byte ID path
    // exceeds `MAX_UNIX_SOCKET_PATH_BYTES` (103) while the compact hashed
    // `@<24-hex>.sock` fallback stays well within it on both Linux and macOS.
    let root = tmp.path().join("state-sheprd-daemon-root");
    let paths = DaemonPaths::from_root(&root);
    paths.ensure_layout().unwrap();

    let id = TerminalId::new("t".repeat(MAX_PATH_ID_LEN)).unwrap();
    let sock = paths.pty_socket_path(&id).unwrap();
    assert!(unix_path_byte_len(&sock) <= MAX_UNIX_SOCKET_PATH_BYTES);
    assert!(sock.file_name().unwrap().to_str().unwrap().starts_with('@'));

    let listener = std::os::unix::net::UnixListener::bind(&sock).unwrap();
    drop(listener);
}

#[test]
fn path_id_validation_rejects_traversal_and_oversize() {
    let root = Path::new("/tmp/sheprd-test-state");
    for bad in ["..", ".", "a/b", r"a\b", "space id", "colon:id", "@hashed"] {
        let id = TerminalId::new(bad).unwrap();
        assert!(matches!(
            pty_socket_path(root, &id),
            Err(Error::InvalidPathComponent { .. })
        ));
        assert!(matches!(
            scrollback_dir(root, &id),
            Err(Error::InvalidPathComponent { .. })
        ));
    }

    let long = TerminalId::new("a".repeat(MAX_PATH_ID_LEN + 1)).unwrap();
    assert!(matches!(
        scrollback_dir(root, &long),
        Err(Error::InvalidPathComponent { .. })
    ));
}

#[test]
fn ensure_layout_creates_private_directories() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("daemon");
    let paths = DaemonPaths::from_root(&root);
    paths.ensure_layout().unwrap();

    assert!(root.is_dir());
    assert!(paths.ptys_dir().is_dir());
    assert!(paths.scrollback_root().is_dir());

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = fs::metadata(&root).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o700);

        // A world-accessible directory must be rejected.
        let shared = tmp.path().join("shared");
        fs::create_dir(&shared).unwrap();
        fs::set_permissions(&shared, fs::Permissions::from_mode(0o755)).unwrap();
        assert!(matches!(
            ensure_private_dir(&shared),
            Err(Error::NotPrivateDir { .. })
        ));
    }
}
