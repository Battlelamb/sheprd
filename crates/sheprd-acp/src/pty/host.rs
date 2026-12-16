//! Cross-platform `PtyHost` abstraction for native PTY shells.
//!
//! PR 3 provides the safe Unix (`openpty` + `setsid` + `TIOCSWINSZ`) backend;
//! Windows keeps an explicit unsupported stub that PR 5 replaces with ConPTY
//! without changing the detached `pty-holder` or wire framing.

#[cfg(any(unix, test))]
use std::path::Path;
use std::{
    ffi::OsString,
    io::{Read, Write},
    path::PathBuf,
};

use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use sheprd_daemon::holder_protocol::Process;

#[cfg(not(unix))]
use super::Error;
use super::Result;

/// Default terminal width used when no column count is given.
pub(crate) const DEFAULT_COLS: u16 = 80;
/// Default terminal height used when no row count is given.
pub(crate) const DEFAULT_ROWS: u16 = 24;
/// Default `TERM` value injected when neither config nor environment provides one.
#[cfg_attr(not(unix), allow(dead_code))]
pub(crate) const DEFAULT_TERM: &str = "xterm-256color";

/// Process exit outcome observed from a [`PtyHost`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct PtyExitStatus {
    pub code: Option<i32>,
    pub signal: Option<i32>,
}

/// Configuration for spawning a command inside a new pseudo-terminal.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct PtySpawnConfig {
    pub argv: Vec<String>,
    pub cols: u16,
    pub cwd: PathBuf,
    pub env: Vec<(String, String)>,
    /// Per-terminal secret injected as `OSC7577_TOKEN`. When `None`,
    /// [`generate_osc7577_token`] generates a fresh token automatically.
    pub osc7577_token: Option<String>,
    pub pixel_h: u16,
    pub pixel_w: u16,
    pub rows: u16,
    /// Optional `sheprd-acp` executable path used on Unix to invoke
    /// `pty-exec -- <program> [args...]` so the child becomes a new session
    /// leader with the slave PTY as its controlling terminal without `unsafe`.
    pub session_helper: Option<PathBuf>,
}

impl Default for PtySpawnConfig {
    fn default() -> Self {
        Self {
            argv: Vec::new(),
            cols: DEFAULT_COLS,
            cwd: std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")),
            env: Vec::new(),
            osc7577_token: None,
            pixel_h: 0,
            pixel_w: 0,
            rows: DEFAULT_ROWS,
            session_helper: None,
        }
    }
}

/// Platform-neutral handle to one live pseudo-terminal child process.
pub(crate) trait PtyHost: Send {
    /// Clones a blocking reader handle over the PTY output stream so a
    /// dedicated reader thread can stream bytes without locking writes/resizes.
    fn try_clone_reader(&self) -> Result<Box<dyn Read + Send>>;

    /// Clones a blocking writer handle over the PTY input stream so a dedicated
    /// writer thread can absorb large pastes without stalling the holder loop.
    fn try_clone_writer(&self) -> Result<Box<dyn Write + Send>>;

    /// Reads raw bytes emitted by the PTY child (`Ok(0)` on clean EOF).
    #[allow(dead_code)]
    fn read_output(&mut self, buf: &mut [u8]) -> Result<usize>;

    /// Writes raw user input or terminal replies into the PTY child.
    #[allow(dead_code)]
    fn write_input(&mut self, bytes: &[u8]) -> Result<()>;

    /// Updates the PTY window geometry (`TIOCSWINSZ` on Unix, ConPTY resize on Windows).
    fn resize(&self, cols: u16, rows: u16, pixel_w: u16, pixel_h: u16) -> Result<()>;

    /// Delivers an OS signal number to the PTY foreground process group.
    fn signal(&self, sig: i32) -> Result<()>;

    /// Forcefully terminates the PTY child process group.
    fn kill(&mut self) -> Result<()>;

    /// Best-effort live working directory of the foreground process (fallback
    /// for shells that do not emit OSC 7).
    fn foreground_cwd(&self) -> Option<PathBuf>;

    /// Best-effort identity of the foreground process running on this PTY.
    fn foreground_process(&self) -> Option<Process>;

    /// Non-blocking check for child process termination.
    fn try_wait_exit(&mut self) -> Result<Option<PtyExitStatus>>;

    /// OS process ID of the direct PTY child.
    fn pid(&self) -> u32;

    /// The `OSC7577_TOKEN` injected into the PTY child's environment.
    #[allow(dead_code)]
    fn osc7577_token(&self) -> &str;
}

/// Spawns a platform [`PtyHost`] for `config`.
pub(crate) fn spawn(config: PtySpawnConfig) -> Result<Box<dyn PtyHost>> {
    #[cfg(unix)]
    {
        Ok(Box::new(super::unix::UnixPtyHost::spawn(config)?))
    }
    #[cfg(windows)]
    {
        windows_stub::spawn(config)
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = config;
        Err(Error::UnsupportedPlatform)
    }
}

/// Generates a random 32-character URL-safe ASCII secret suitable for
/// `OSC7577_TOKEN` (spec requires 22..=64 URL-safe characters).
pub(crate) fn generate_osc7577_token() -> String {
    let mut raw = [0u8; 24];
    raw[..16].copy_from_slice(uuid::Uuid::new_v4().as_bytes());
    raw[16..].copy_from_slice(&uuid::Uuid::new_v4().as_bytes()[..8]);
    URL_SAFE_NO_PAD.encode(raw)
}

/// Validates that `token` obeys the OSC 7577 secret format (22..=64 URL-safe
/// ASCII characters).
pub(crate) fn osc7577_token_is_valid(token: &str) -> bool {
    (22..=64).contains(&token.len())
        && token
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'))
}

/// Resolves the effective `OSC7577_TOKEN` for a spawn configuration, keeping a
/// caller-provided valid token or generating a fresh random one.
#[cfg_attr(not(unix), allow(dead_code))]
pub(crate) fn resolve_osc7577_token(requested: Option<String>) -> String {
    requested
        .filter(|token| osc7577_token_is_valid(token))
        .unwrap_or_else(generate_osc7577_token)
}

/// Clamps terminal dimensions so `0` falls back to sensible defaults.
pub(crate) fn normalize_dimensions(cols: u16, rows: u16) -> (u16, u16) {
    let cols = if cols == 0 { DEFAULT_COLS } else { cols };
    let rows = if rows == 0 { DEFAULT_ROWS } else { rows };
    (cols, rows)
}

/// Returns the user's default login shell argv for the current platform.
pub(crate) fn default_login_shell() -> Vec<String> {
    #[cfg(unix)]
    {
        default_unix_login_shell(std::env::var_os("SHELL"))
    }
    #[cfg(windows)]
    {
        default_windows_shell(std::env::var_os("COMSPEC"))
    }
    #[cfg(not(any(unix, windows)))]
    {
        vec!["/bin/sh".to_owned()]
    }
}

#[cfg(any(unix, test))]
pub(crate) fn default_unix_login_shell(shell_env: Option<OsString>) -> Vec<String> {
    let shell = shell_env
        .and_then(|value| value.into_string().ok())
        .map(|value| value.trim().to_owned())
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| "/bin/sh".to_owned());
    let name = Path::new(&shell)
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("");
    if matches!(name, "bash" | "zsh" | "fish" | "ksh" | "mksh" | "ash") {
        vec![shell, "-l".to_owned()]
    } else {
        vec![shell]
    }
}

#[cfg(any(windows, test))]
#[allow(dead_code)]
pub(crate) fn default_windows_shell(comspec: Option<OsString>) -> Vec<String> {
    let shell = comspec
        .and_then(|value| value.into_string().ok())
        .map(|value| value.trim().to_owned())
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| "cmd.exe".to_owned());
    vec![shell]
}

#[cfg(windows)]
mod windows_stub {
    use super::{Error, PtyHost, PtySpawnConfig, Result};

    /// Windows ConPTY backend lands in PR 5 (`feat/sheprd-daemon-pr5-windows`).
    pub(super) fn spawn(_config: PtySpawnConfig) -> Result<Box<dyn PtyHost>> {
        Err(Error::UnsupportedPlatform)
    }
}
