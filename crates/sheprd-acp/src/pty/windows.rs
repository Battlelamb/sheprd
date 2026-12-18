//! Windows ConPTY [`PtyHost`] support and cross-platform Windows launch helpers.
//!
//! Pure helpers (ConPTY `COORD` translation, command-line quoting, shell
//! selection, case-insensitive UTF-16 environment blocks, OSC 7 drive-path
//! normalization, and signal mapping) compile on every platform so Linux/macOS
//! CI exercises them directly. The narrow Win32 FFI lives in `conpty.rs`.

#![cfg_attr(not(windows), allow(dead_code))]

#[cfg(windows)]
mod conpty;

#[cfg(windows)]
pub(crate) use conpty::{WindowsPtyHost, terminate_pid_matching_exe};

use std::{
    collections::BTreeMap,
    ffi::{OsStr, OsString},
    io,
    path::{Path, PathBuf},
};

use sheprd_client::task_scheduler::windows_word;

use super::{
    Error, Result,
    host::{DEFAULT_TERM, default_windows_shell, normalize_dimensions},
};

/// `ERROR_BROKEN_PIPE`: write end of the ConPTY output pipe closed.
const ERROR_BROKEN_PIPE: i32 = 109;
/// `ERROR_NO_DATA`: pipe is being closed.
const ERROR_NO_DATA: i32 = 232;

/// Action taken by [`WindowsPtyHost::signal`] for a POSIX signal number.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum WindowsSignalAction {
    /// Deliver Ctrl-C (`0x03`) through the ConPTY input stream.
    CtrlC,
    /// Deliver Ctrl-\ (`0x1c`) through the ConPTY input stream.
    CtrlBreak,
    /// No-op signal on Windows (e.g., `SIGCHLD`, `SIGCONT`, `SIGWINCH`).
    Ignore,
    /// Terminate the child process with the given exit code.
    Terminate(u32),
}

/// Converts normalized terminal dimensions into a valid positive ConPTY `COORD`
/// `(cols, rows)` pair clamped to `1..=i16::MAX`.
pub(crate) fn conpty_coord(cols: u16, rows: u16) -> (i16, i16) {
    let (cols, rows) = normalize_dimensions(cols, rows);
    let x = i16::try_from(cols).unwrap_or(i16::MAX).max(1);
    let y = i16::try_from(rows).unwrap_or(i16::MAX).max(1);
    (x, y)
}

/// Formats `argv` into a Windows `CreateProcessW` command line following the
/// C runtime's `CommandLineToArgvW` quoting rules.
pub(crate) fn quote_windows_cmdline(argv: &[String]) -> String {
    argv.iter()
        .map(|arg| windows_word(arg))
        .collect::<Vec<_>>()
        .join(" ")
}

/// Resolves the command line to spawn inside Windows ConPTY.
///
/// Uses `requested` verbatim when non-empty; otherwise prefers `pwsh.exe`,
/// then `powershell.exe`, then `COMSPEC` / `cmd.exe`.
#[cfg_attr(not(any(windows, test)), allow(dead_code))]
pub(crate) fn resolve_windows_shell(requested: &[String]) -> Vec<String> {
    let path_env = std::env::var_os("PATH");
    resolve_windows_shell_with(
        requested,
        |name| find_executable_in_path(name, path_env.as_deref()),
        std::env::var_os("COMSPEC"),
    )
}

/// Pure testable core of [`resolve_windows_shell`].
#[cfg_attr(not(any(windows, test)), allow(dead_code))]
pub(crate) fn resolve_windows_shell_with(
    requested: &[String],
    find_on_path: impl Fn(&str) -> Option<PathBuf>,
    comspec: Option<OsString>,
) -> Vec<String> {
    if !requested.is_empty() {
        return requested.to_vec();
    }
    for candidate in ["pwsh.exe", "powershell.exe"] {
        if let Some(found) = find_on_path(candidate) {
            return vec![found.to_string_lossy().into_owned()];
        }
    }
    default_windows_shell(comspec)
}

/// Searches `path_env` for a file named `executable`.
#[cfg_attr(not(any(windows, test)), allow(dead_code))]
pub(crate) fn find_executable_in_path(
    executable: &str,
    path_env: Option<&OsStr>,
) -> Option<PathBuf> {
    let path_env = path_env?;
    for dir in std::env::split_paths(path_env) {
        if dir.as_os_str().is_empty() {
            continue;
        }
        let candidate = dir.join(executable);
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    None
}

/// Normalizes RFC 8089 OSC 7 drive paths (e.g., `/C:/Users/Alice`) into native
/// Windows drive paths (`C:\Users\Alice`), leaving all other paths untouched.
pub(crate) fn normalize_windows_cwd(path: &Path) -> PathBuf {
    let Some(text) = path.to_str() else {
        return path.to_path_buf();
    };
    let bytes = text.as_bytes();
    if bytes.len() >= 3
        && bytes[0] == b'/'
        && bytes[1].is_ascii_alphabetic()
        && bytes[2] == b':'
        && (bytes.len() == 3 || matches!(bytes[3], b'/' | b'\\'))
    {
        let normalized = text[1..].replace('/', "\\");
        return PathBuf::from(normalized);
    }
    path.to_path_buf()
}

/// Maps a POSIX signal number from `DaemonToHolder::Signal` to a Windows ConPTY
/// action. Rejects non-positive or out-of-range signal numbers.
pub(crate) fn classify_signal(sig: i32) -> Result<WindowsSignalAction> {
    if sig <= 0 || sig > 64 {
        return Err(Error::InvalidSignal { sig });
    }
    let action = match sig {
        2 => WindowsSignalAction::CtrlC,
        3 => WindowsSignalAction::CtrlBreak,
        17 | 18 | 28 => WindowsSignalAction::Ignore,
        9 => WindowsSignalAction::Terminate(137),
        other => WindowsSignalAction::Terminate(128 + other as u32),
    };
    Ok(action)
}

/// Builds a sorted, case-insensitively deduplicated UTF-16 environment block
/// (`KEY=VALUE\0...\0\0`) suitable for `CreateProcessW` with
/// `CREATE_UNICODE_ENVIRONMENT`.
///
/// Always injects `OSC7577_TOKEN` last so caller overrides cannot spoof it, and
/// ensures `TERM` defaults to [`DEFAULT_TERM`] when unset or empty.
pub(crate) fn build_windows_env_block(
    base: &[(OsString, OsString)],
    overrides: &[(String, String)],
    osc7577_token: &str,
) -> Vec<u16> {
    let mut merged: BTreeMap<Vec<u16>, (String, String)> = BTreeMap::new();

    for (raw_key, raw_val) in base {
        let key = raw_key.to_string_lossy();
        let val = raw_val.to_string_lossy();
        if !valid_inherited_env_key(&key) || val.contains('\0') {
            continue;
        }
        merged.insert(env_sort_key(&key), (key.into_owned(), val.into_owned()));
    }

    for (key, val) in overrides {
        if !valid_override_env_key(key) || val.contains('\0') {
            continue;
        }
        merged.insert(env_sort_key(key), (key.clone(), val.clone()));
    }

    let term_key = env_sort_key("TERM");
    let has_non_empty_term = merged
        .get(&term_key)
        .is_some_and(|(_, value)| !value.is_empty());
    if !has_non_empty_term {
        merged.insert(term_key, ("TERM".to_owned(), DEFAULT_TERM.to_owned()));
    }

    let token_key = env_sort_key(crate::resume::TOKEN_ENV);
    merged.insert(
        token_key,
        (
            crate::resume::TOKEN_ENV.to_owned(),
            osc7577_token.to_owned(),
        ),
    );

    let mut block = Vec::new();
    for (key, value) in merged.into_values() {
        block.extend(key.encode_utf16());
        block.push(u16::from(b'='));
        block.extend(value.encode_utf16());
        block.push(0);
    }
    if block.is_empty() {
        block.push(0);
    }
    block.push(0);
    block
}

/// Returns `true` when `error` represents clean EOF on a Windows anonymous pipe
/// (the ConPTY write end closed after the child exited).
#[cfg_attr(not(any(windows, test)), allow(dead_code))]
pub(crate) fn is_windows_pipe_eof(error: &io::Error) -> bool {
    error.kind() == io::ErrorKind::BrokenPipe
        || matches!(
            error.raw_os_error(),
            Some(ERROR_BROKEN_PIPE | ERROR_NO_DATA)
        )
}

/// Extracts a human-readable process name from `argv[0]`.
#[cfg_attr(not(any(windows, test)), allow(dead_code))]
pub(crate) fn program_display_name(program: &str) -> String {
    let normalized = program.replace('\\', "/");
    normalized
        .rsplit('/')
        .next()
        .filter(|segment| !segment.is_empty())
        .unwrap_or(program)
        .to_owned()
}

/// Case-insensitively compares two Windows executable paths, stripping any
/// extended-length `\\?\` prefix and normalizing separators.
pub(crate) fn windows_paths_same_executable(actual: &Path, expected: &Path) -> bool {
    let normalize = |path: &Path| {
        let raw = path.to_string_lossy();
        let stripped = raw.strip_prefix(r"\\?\").unwrap_or(&raw);
        stripped.replace('/', "\\").to_ascii_lowercase()
    };
    normalize(actual) == normalize(expected)
}

fn env_sort_key(key: &str) -> Vec<u16> {
    key.to_uppercase().encode_utf16().collect()
}

fn valid_inherited_env_key(key: &str) -> bool {
    if key.is_empty() || key.contains('\0') {
        return false;
    }
    // Windows keeps per-drive current directories in hidden `=C:` entries.
    if let Some(rest) = key.strip_prefix('=') {
        !rest.is_empty() && !rest.contains('=')
    } else {
        !key.contains('=')
    }
}

fn valid_override_env_key(key: &str) -> bool {
    !key.is_empty() && !key.contains(['=', '\0'])
}
