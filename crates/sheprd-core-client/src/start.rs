//! Starting a core when none is running, or restarting one that cannot start
//! terminals: the user's own `herdr-core`, or the copy bundled beside the app.

use crate::{Error, Result};
use std::{
    io::Read,
    path::Path,
    process::{Command, Stdio},
    time::{Duration, Instant},
};

/// The core's executable name; `hc` is only a link to it.
pub const PROGRAM: &str = if cfg!(windows) {
    "herdr-core.exe"
} else {
    "herdr-core"
};

/// Output of a failed start kept for diagnostics.
const MAX_STDERR: u64 = 4 << 10;

/// Runs `binary server start`, which returns once the session's core
/// listens, and waits at most `timeout`. `configure` sets the environment,
/// such as the login shell's. Blocking: never call it on the UI thread.
pub fn start(binary: &Path, configure: impl FnOnce(&mut Command), timeout: Duration) -> Result<()> {
    server(binary, "start", configure, timeout)
}

/// Runs `binary server restart`, which replaces the session's core with
/// one from `binary` and returns once it listens; programs in its terminals
/// keep running. For a core that cannot start terminals ([`Error::stale_core`]).
/// Blocking, as [`start`] is.
pub fn restart(
    binary: &Path,
    configure: impl FnOnce(&mut Command),
    timeout: Duration,
) -> Result<()> {
    server(binary, "restart", configure, timeout)
}

fn server(
    binary: &Path,
    verb: &str,
    configure: impl FnOnce(&mut Command),
    timeout: Duration,
) -> Result<()> {
    #[cfg(target_os = "macos")]
    let mut command = {
        // Keep the higher limit local to the core. Pass the path and all
        // arguments verbatim, and exec so the timeout still owns the child.
        let limits = sheprd_client::core_bridge::CORE_FILE_LIMIT;
        let mut shell = sheprd_client::new_command("/bin/sh");
        shell
            .args(["-c", &format!("{limits}\nexec \"$@\""), "sh"])
            .arg(binary);
        shell
    };
    #[cfg(not(target_os = "macos"))]
    let mut command = sheprd_client::new_command(binary);
    command
        .args(["server", verb, "--json"])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped());
    configure(&mut command);
    let start_error = |source| Error::Start {
        binary: binary.to_owned(),
        source,
    };
    let mut child = command.spawn().map_err(start_error)?;
    let deadline = Instant::now() + timeout;
    let status = loop {
        if let Some(status) = child.try_wait().map_err(start_error)? {
            break status;
        }
        if Instant::now() >= deadline {
            // Only the start command dies here; a core it started keeps running.
            let _ = child.kill();
            let _ = child.wait();
            return Err(Error::StartTimeout(timeout));
        }
        std::thread::sleep(Duration::from_millis(25));
    };
    if status.success() {
        return Ok(());
    }
    let mut stderr = String::new();
    if let Some(pipe) = child.stderr.take() {
        let _ = pipe.take(MAX_STDERR).read_to_string(&mut stderr);
    }
    Err(Error::StartFailed { status, stderr })
}
