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
    assert_eq!(daemon_socket_path_unix(root), root.join("daemon.sock"));
    assert_eq!(
        daemon_socket_path_windows(),
        PathBuf::from(r"\\.\pipe\sheprd-daemon")
    );
    assert_eq!(
        pty_socket_path_unix(root, term_id.as_str()),
        root.join("ptys").join("term-01_a.sock")
    );
    assert_eq!(
        pty_socket_path_windows(term_id.as_str()),
        PathBuf::from(r"\\.\pipe\sheprd-pty-term-01_a")
    );
    assert_eq!(
        paths.scrollback_dir(&term_id).unwrap(),
        root.join("scrollback").join("term-01_a")
    );
}

#[test]
fn path_id_validation_rejects_traversal_and_oversize() {
    let root = Path::new("/tmp/sheprd-test-state");
    for bad in ["..", ".", "a/b", r"a\b", "space id", "colon:id"] {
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
