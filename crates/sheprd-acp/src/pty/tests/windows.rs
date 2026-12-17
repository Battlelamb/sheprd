use std::{
    ffi::OsString,
    io,
    path::{Path, PathBuf},
};

use crate::pty::{
    Error,
    host::{DEFAULT_COLS, DEFAULT_ROWS, DEFAULT_TERM},
    windows::{
        WindowsSignalAction, build_windows_env_block, classify_signal, conpty_coord,
        find_executable_in_path, is_windows_pipe_eof, normalize_windows_cwd, program_display_name,
        quote_windows_cmdline, resolve_windows_shell_with,
    },
};

#[test]
fn conpty_coord_normalizes_zero_and_clamps_to_i16_max() {
    assert_eq!(
        conpty_coord(0, 0),
        (
            i16::try_from(DEFAULT_COLS).unwrap(),
            i16::try_from(DEFAULT_ROWS).unwrap()
        )
    );
    assert_eq!(conpty_coord(120, 40), (120, 40));
    assert_eq!(conpty_coord(u16::MAX, u16::MAX), (i16::MAX, i16::MAX));
    assert_eq!(conpty_coord(1, 1), (1, 1));
}

#[test]
fn windows_cmdline_quoting_handles_spaces_quotes_backslashes_and_empty_args() {
    assert_eq!(
        quote_windows_cmdline(&[
            r"C:\Program Files\PowerShell\7\pwsh.exe".to_owned(),
            "-NoProfile".to_owned(),
            "-Command".to_owned(),
            r#"Write-Host "hello world""#.to_owned(),
        ]),
        r#""C:\Program Files\PowerShell\7\pwsh.exe" -NoProfile -Command "Write-Host \"hello world\"""#
    );
    assert_eq!(
        quote_windows_cmdline(&[
            "cmd.exe".to_owned(),
            String::new(),
            r"C:\Dir With Space\".to_owned(),
            r#"a\"b"#.to_owned(),
        ]),
        r#"cmd.exe "" "C:\Dir With Space\\" "a\\\"b""#
    );
}

#[test]
fn windows_shell_selection_prefers_explicit_then_pwsh_then_powershell_then_comspec() {
    let explicit = vec!["git-bash.exe".to_owned(), "-i".to_owned()];
    assert_eq!(
        resolve_windows_shell_with(&explicit, |_| Some(PathBuf::from("pwsh.exe")), None),
        explicit
    );

    assert_eq!(
        resolve_windows_shell_with(
            &[],
            |name| (name == "pwsh.exe").then(|| PathBuf::from(r"C:\pwsh\pwsh.exe")),
            Some(OsString::from(r"C:\Windows\System32\cmd.exe")),
        ),
        vec![r"C:\pwsh\pwsh.exe"]
    );

    assert_eq!(
        resolve_windows_shell_with(
            &[],
            |name| (name == "powershell.exe").then(|| PathBuf::from(r"C:\ps\powershell.exe")),
            Some(OsString::from(r"C:\Windows\System32\cmd.exe")),
        ),
        vec![r"C:\ps\powershell.exe"]
    );

    assert_eq!(
        resolve_windows_shell_with(
            &[],
            |_| None,
            Some(OsString::from(r"C:\Windows\System32\cmd.exe")),
        ),
        vec![r"C:\Windows\System32\cmd.exe"]
    );

    assert_eq!(
        resolve_windows_shell_with(&[], |_| None, None),
        vec!["cmd.exe"]
    );
}

#[test]
fn find_executable_in_path_locates_existing_file() {
    let tmp = tempfile::tempdir().unwrap();
    let bin = tmp.path().join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    let exe = bin.join("pwsh.exe");
    std::fs::write(&exe, b"").unwrap();

    let path_env = std::env::join_paths([tmp.path(), &bin]).unwrap();
    assert_eq!(
        find_executable_in_path("pwsh.exe", Some(path_env.as_os_str())),
        Some(exe)
    );
    assert_eq!(
        find_executable_in_path("missing.exe", Some(path_env.as_os_str())),
        None
    );
}

#[test]
fn normalize_windows_cwd_converts_osc7_drive_paths() {
    assert_eq!(
        normalize_windows_cwd(Path::new("/C:/Users/Alice/repo")),
        PathBuf::from(r"C:\Users\Alice\repo")
    );
    assert_eq!(
        normalize_windows_cwd(Path::new("/d:/work")),
        PathBuf::from(r"d:\work")
    );
    assert_eq!(normalize_windows_cwd(Path::new("/C:")), PathBuf::from("C:"));
    assert_eq!(
        normalize_windows_cwd(Path::new(r"C:\Users\Alice")),
        PathBuf::from(r"C:\Users\Alice")
    );
    assert_eq!(
        normalize_windows_cwd(Path::new("/usr/local/bin")),
        PathBuf::from("/usr/local/bin")
    );
}

#[test]
fn classify_signal_translates_posix_signals_and_rejects_out_of_range() {
    assert_eq!(classify_signal(2).unwrap(), WindowsSignalAction::CtrlC);
    assert_eq!(classify_signal(3).unwrap(), WindowsSignalAction::CtrlBreak);
    assert_eq!(classify_signal(17).unwrap(), WindowsSignalAction::Ignore);
    assert_eq!(classify_signal(18).unwrap(), WindowsSignalAction::Ignore);
    assert_eq!(classify_signal(28).unwrap(), WindowsSignalAction::Ignore);
    assert_eq!(
        classify_signal(9).unwrap(),
        WindowsSignalAction::Terminate(137)
    );
    assert_eq!(
        classify_signal(15).unwrap(),
        WindowsSignalAction::Terminate(143)
    );
    assert_eq!(
        classify_signal(1).unwrap(),
        WindowsSignalAction::Terminate(129)
    );
    assert!(matches!(
        classify_signal(0),
        Err(Error::InvalidSignal { sig: 0 })
    ));
    assert!(matches!(
        classify_signal(-1),
        Err(Error::InvalidSignal { sig: -1 })
    ));
    assert!(matches!(
        classify_signal(65),
        Err(Error::InvalidSignal { sig: 65 })
    ));
}

#[test]
fn windows_env_block_dedups_case_insensitively_sorts_and_protects_token() {
    let base = vec![
        (OsString::from("Path"), OsString::from(r"C:\Windows")),
        (OsString::from("=C:"), OsString::from(r"C:\Users\Alice")),
        (OsString::from("TERM"), OsString::from("")),
        (OsString::from("BAD\0KEY"), OsString::from("ignored")),
    ];
    let overrides = vec![
        ("PATH".to_owned(), r"C:\Custom;C:\Windows".to_owned()),
        (crate::resume::TOKEN_ENV.to_owned(), "spoofed".to_owned()),
        ("osc7577_token".to_owned(), "spoofed-lower".to_owned()),
        ("BAD=KEY".to_owned(), "ignored".to_owned()),
        ("FOO".to_owned(), "bar".to_owned()),
    ];
    let token = "valid_token_0123456789abcdef";
    let block = build_windows_env_block(&base, &overrides, token);

    // Must terminate with double NUL.
    assert!(block.ends_with(&[0, 0]));
    let entries: Vec<String> = block[..block.len() - 2]
        .split(|&unit| unit == 0)
        .map(String::from_utf16_lossy)
        .collect();

    assert!(entries.contains(&"=C:=C:\\Users\\Alice".to_owned()));
    assert!(entries.contains(&"FOO=bar".to_owned()));
    assert!(entries.contains(&r"PATH=C:\Custom;C:\Windows".to_owned()));
    assert!(!entries.iter().any(|e| e.starts_with("Path=")));
    assert!(entries.contains(&format!("TERM={DEFAULT_TERM}")));
    assert!(entries.contains(&format!("{}={token}", crate::resume::TOKEN_ENV)));
    assert!(!entries.iter().any(|e| e.contains("spoofed")));
    assert!(!entries.iter().any(|e| e.starts_with("BAD")));

    // Verify strict case-insensitive UTF-16 sorting required by CreateProcessW.
    let keys: Vec<Vec<u16>> = entries
        .iter()
        .map(|entry| {
            let split_at = if let Some(rest) = entry.strip_prefix('=') {
                rest.find('=').map(|idx| idx + 1).unwrap_or(entry.len())
            } else {
                entry.find('=').unwrap_or(entry.len())
            };
            entry[..split_at].to_uppercase().encode_utf16().collect()
        })
        .collect();
    let mut sorted = keys.clone();
    sorted.sort();
    assert_eq!(keys, sorted);
}

#[test]
fn pipe_eof_and_program_display_name_helpers() {
    assert!(is_windows_pipe_eof(&io::Error::from(
        io::ErrorKind::BrokenPipe
    )));
    assert!(is_windows_pipe_eof(&io::Error::from_raw_os_error(109)));
    assert!(is_windows_pipe_eof(&io::Error::from_raw_os_error(232)));
    assert!(!is_windows_pipe_eof(&io::Error::from(
        io::ErrorKind::TimedOut
    )));

    assert_eq!(
        program_display_name(r"C:\Program Files\PowerShell\7\pwsh.exe"),
        "pwsh.exe"
    );
    assert_eq!(program_display_name("cmd.exe"), "cmd.exe");

    assert!(crate::pty::windows::windows_paths_same_executable(
        Path::new(r"\\?\C:\Program Files\Sheprd\sheprd-acp.exe"),
        Path::new(r"c:/program files/sheprd/SHEPRD-ACP.EXE"),
    ));
    assert!(!crate::pty::windows::windows_paths_same_executable(
        Path::new(r"C:\Program Files\Editor\code.exe"),
        Path::new(r"C:\Program Files\Sheprd\sheprd-acp.exe"),
    ));
}
