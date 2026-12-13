//! OS-level filesystem sandboxing, strict environment allowlisting, cross-platform
//! process-tree teardown (Unix process groups + Windows Job Objects), and
//! deadline-bounded pipe writes for bot ACP/CLI turns.

use super::{Error, Result};
use std::{
    ffi::{OsStr, OsString},
    fs,
    io::Write,
    path::{Path, PathBuf},
    process::{ChildStdin, ChildStdout, Command, ExitStatus, Stdio},
    sync::mpsc::{self, RecvTimeoutError},
    thread,
    time::{Duration, Instant},
};

#[cfg(target_os = "macos")]
const SANDBOX_EXEC: &str = "/usr/bin/sandbox-exec";

#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// Safe non-secret environment variables propagated into isolated bot turns.
const SAFE_ENV_VARS: &[&str] = &[
    "LANG",
    "LC_ALL",
    "LC_CTYPE",
    "TZ",
    "SSL_CERT_FILE",
    "SSL_CERT_DIR",
    "SYSTEMROOT",
    "COMSPEC",
    "WINDIR",
];

/// Fresh isolated per-turn directories (working directory, fake HOME, fake TMPDIR).
pub(super) struct TurnSandbox {
    _root: tempfile::TempDir,
    pub(super) cwd: PathBuf,
    pub(super) home: PathBuf,
    pub(super) tmp: PathBuf,
    pub(super) root_canon: PathBuf,
}

impl TurnSandbox {
    pub(super) fn create() -> Result<Self> {
        let root = tempfile::Builder::new()
            .prefix("sheprd-bot-acp-")
            .tempdir()?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(root.path(), fs::Permissions::from_mode(0o700))?;
        }
        let root_canon = fs::canonicalize(root.path()).unwrap_or_else(|_| root.path().to_owned());
        let cwd = root_canon.join("work");
        let home = root_canon.join("home");
        let tmp = root_canon.join("tmp");
        for dir in [&cwd, &home, &tmp] {
            fs::create_dir_all(dir)?;
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                fs::set_permissions(dir, fs::Permissions::from_mode(0o700))?;
            }
        }
        Ok(Self {
            _root: root,
            cwd,
            home,
            tmp,
            root_canon,
        })
    }
}

/// Whether this host can enforce an OS-level filesystem sandbox around an ACP
/// or CLI agent turn that does not disable built-in tools.
#[cfg(test)]
pub(super) fn os_sandbox_available(path: Option<&OsStr>) -> bool {
    #[cfg(target_os = "macos")]
    {
        let _ = path;
        Path::new(SANDBOX_EXEC).is_file()
    }
    #[cfg(target_os = "linux")]
    {
        let Some(bwrap) = sheprd_client::agent_manage::find_program("bwrap", path) else {
            return false;
        };
        sheprd_client::new_command(bwrap)
            .args(["--ro-bind", "/", "/", "--", "/bin/true"])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .is_ok_and(|s| s.success())
    }
    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    {
        let _ = path;
        false
    }
}

/// Builds a sandboxed `Command` with a cleared, allowlisted environment.
///
/// When `tools_disabled` is `false` (any generic ACP agent or Codex), an
/// OS-level filesystem sandbox is mandatory: if unavailable on the host, this
/// fails closed with [`Error::Sandbox`].
#[allow(clippy::too_many_arguments)]
pub(super) fn build_command(
    program: &OsStr,
    args: &[OsString],
    sandbox: &TurnSandbox,
    extra_rw: &[&Path],
    path: &OsStr,
    extra_env: &[(String, String)],
    tools_disabled: bool,
    stdout_piped: bool,
) -> Result<Command> {
    let real_home = sheprd_client::local_path::home_dir();
    let mut rw_dirs = vec![sandbox.root_canon.clone()];
    for dir in extra_rw {
        rw_dirs.push(fs::canonicalize(dir).unwrap_or_else(|_| (*dir).to_owned()));
    }

    let mut cmd = wrap_os_sandbox(
        program,
        args,
        &sandbox.cwd,
        &rw_dirs,
        real_home.as_deref(),
        path,
        tools_disabled,
    )?;

    apply_clean_env(
        &mut cmd,
        sandbox,
        path,
        if tools_disabled { extra_env } else { &[] },
    );
    cmd.current_dir(&sandbox.cwd)
        .stdin(Stdio::piped())
        .stdout(if stdout_piped {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stderr(Stdio::null());
    Ok(cmd)
}

#[cfg(test)]
pub(super) fn build_unsandboxed_test_command(
    program: &OsStr,
    args: &[OsString],
    sandbox: &TurnSandbox,
    path: &OsStr,
) -> Command {
    let mut cmd = sheprd_client::new_command(program);
    cmd.args(args);
    apply_clean_env(&mut cmd, sandbox, path, &[]);
    cmd.current_dir(&sandbox.cwd)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    cmd
}

fn apply_clean_env(
    cmd: &mut Command,
    sandbox: &TurnSandbox,
    path: &OsStr,
    extra_env: &[(String, String)],
) {
    cmd.env_clear();
    cmd.env("PATH", path)
        .env("HOME", &sandbox.home)
        .env("TMPDIR", &sandbox.tmp)
        .env("TEMP", &sandbox.tmp)
        .env("TMP", &sandbox.tmp)
        .env("NO_COLOR", "1")
        .env("CLICOLOR", "0")
        .env("TERM", "dumb");
    for name in SAFE_ENV_VARS {
        if let Some(val) = std::env::var_os(name) {
            cmd.env(name, val);
        }
    }
    for (k, v) in extra_env {
        cmd.env(k, v);
    }
}

#[cfg(target_os = "macos")]
fn wrap_os_sandbox(
    program: &OsStr,
    args: &[OsString],
    _cwd: &Path,
    rw_dirs: &[PathBuf],
    real_home: Option<&Path>,
    _path: &OsStr,
    tools_disabled: bool,
) -> Result<Command> {
    if !Path::new(SANDBOX_EXEC).is_file() {
        if tools_disabled {
            let mut cmd = sheprd_client::new_command(program);
            cmd.args(args);
            return Ok(cmd);
        }
        return Err(Error::Sandbox);
    }
    let profile = macos_sbpl_profile(program, rw_dirs, real_home);
    let mut cmd = sheprd_client::new_command(SANDBOX_EXEC);
    cmd.arg("-p").arg(profile).arg(program).args(args);
    Ok(cmd)
}

#[cfg(target_os = "macos")]
fn sbpl_escape(path: &Path) -> String {
    path.to_string_lossy()
        .replace('\\', "\\\\")
        .replace('"', "\\\"")
}

#[cfg(target_os = "macos")]
fn macos_sbpl_profile(program: &OsStr, rw_dirs: &[PathBuf], real_home: Option<&Path>) -> String {
    // Default-deny all file reads and writes across the entire filesystem,
    // allowing only minimal system runtime/certificate paths, the fresh empty
    // per-turn temp directories, and the exact configured executable.
    let mut p = String::from(
        "(version 1)\n\
         (allow default)\n\
         (deny file-write*)\n\
         (deny file-read-data)\n\
         (deny file-read-metadata (subpath \"/Users\"))\n\
         (allow file-write* (literal \"/dev/null\"))\n\
         (allow file-read-data\n\
           (literal \"/\")\n\
           (subpath \"/System\")\n\
           (subpath \"/usr\")\n\
           (subpath \"/bin\")\n\
           (subpath \"/sbin\")\n\
           (subpath \"/dev\")\n\
           (subpath \"/Library/Apple\")\n\
           (subpath \"/Library/Frameworks\")\n\
           (subpath \"/Library/Preferences/Logging\")\n\
           (subpath \"/private/var/db/dyld\")\n\
           (subpath \"/private/var/db/timezone\")\n\
           (subpath \"/private/etc/ssl\")\n\
           (literal \"/private/etc/resolv.conf\")\n\
           (literal \"/private/etc/hosts\")\n\
           (literal \"/private/etc/localtime\")\n\
           (subpath \"/opt/homebrew\")\n\
           (subpath \"/usr/local\"))\n",
    );
    if let Some(home) = real_home {
        let canon = fs::canonicalize(home).unwrap_or_else(|_| home.to_owned());
        p.push_str(&format!(
            "(deny file-read-metadata (subpath \"{}\"))\n",
            sbpl_escape(&canon)
        ));
    }
    for dir in rw_dirs {
        let esc = sbpl_escape(dir);
        p.push_str(&format!(
            "(allow file-read-data (subpath \"{esc}\"))\n\
             (allow file-read-metadata (subpath \"{esc}\"))\n\
             (allow file-write* (subpath \"{esc}\"))\n"
        ));
    }
    let prog_path = Path::new(program);
    if prog_path.is_absolute() {
        let esc = sbpl_escape(prog_path);
        p.push_str(&format!(
            "(allow file-read-data (literal \"{esc}\"))\n\
             (allow file-read-metadata (literal \"{esc}\"))\n"
        ));
        if let Ok(canon) = fs::canonicalize(prog_path)
            && canon != prog_path
        {
            let esc = sbpl_escape(&canon);
            p.push_str(&format!(
                "(allow file-read-data (literal \"{esc}\"))\n\
                 (allow file-read-metadata (literal \"{esc}\"))\n"
            ));
        }
    }
    p
}

#[cfg(target_os = "linux")]
fn wrap_os_sandbox(
    program: &OsStr,
    args: &[OsString],
    cwd: &Path,
    rw_dirs: &[PathBuf],
    real_home: Option<&Path>,
    path: &OsStr,
    tools_disabled: bool,
) -> Result<Command> {
    let Some(bwrap) = sheprd_client::agent_manage::find_program("bwrap", Some(path)) else {
        if tools_disabled {
            let mut cmd = sheprd_client::new_command(program);
            cmd.args(args);
            return Ok(cmd);
        }
        return Err(Error::Sandbox);
    };
    let mut cmd = sheprd_client::new_command(bwrap);
    cmd.args([
        "--unshare-pid",
        "--die-with-parent",
        "--new-session",
        "--proc",
        "/proc",
        "--dev",
        "/dev",
        "--ro-bind",
        "/usr",
        "/usr",
    ]);
    for ro in [
        "/bin",
        "/sbin",
        "/lib",
        "/lib64",
        "/opt",
        "/etc/ssl",
        "/etc/ca-certificates",
        "/etc/resolv.conf",
        "/etc/hosts",
        "/etc/nsswitch.conf",
        "/etc/ld.so.cache",
        "/etc/ld.so.conf",
        "/etc/ld.so.conf.d",
        "/etc/localtime",
    ] {
        cmd.args(["--ro-bind-try", ro, ro]);
    }
    cmd.args(["--tmpfs", "/tmp"]);
    if let Some(home) = real_home {
        let canon = fs::canonicalize(home).unwrap_or_else(|_| home.to_owned());
        cmd.arg("--tmpfs").arg(&canon);
    }
    for dir in rw_dirs {
        cmd.arg("--bind").arg(dir).arg(dir);
    }
    let prog_path = Path::new(program);
    if prog_path.is_absolute() {
        let canon = fs::canonicalize(prog_path).unwrap_or_else(|_| prog_path.to_owned());
        let under_system = ["/usr", "/bin", "/sbin", "/lib", "/lib64", "/opt"]
            .iter()
            .any(|prefix| canon.starts_with(prefix));
        let under_rw = rw_dirs.iter().any(|rw| canon.starts_with(rw));
        if !under_system && !under_rw {
            cmd.arg("--ro-bind").arg(&canon).arg(&canon);
        }
    }
    cmd.arg("--chdir")
        .arg(cwd)
        .arg("--")
        .arg(program)
        .args(args);
    Ok(cmd)
}

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
fn wrap_os_sandbox(
    program: &OsStr,
    args: &[OsString],
    _cwd: &Path,
    _rw_dirs: &[PathBuf],
    _real_home: Option<&Path>,
    _path: &OsStr,
    tools_disabled: bool,
) -> Result<Command> {
    if !tools_disabled {
        return Err(Error::Sandbox);
    }
    let mut cmd = sheprd_client::new_command(program);
    cmd.args(args);
    Ok(cmd)
}

/// Process-tree guard that terminates the child and every descendant on drop
/// or timeout: process group on Unix, Windows Job Object on Windows.
pub(super) struct ChildGuard {
    #[cfg(unix)]
    child: Option<std::process::Child>,
    #[cfg(windows)]
    child: Option<Box<dyn process_wrap::std::ChildWrapper>>,
    #[cfg(not(any(unix, windows)))]
    child: Option<std::process::Child>,
}

impl ChildGuard {
    #[cfg(unix)]
    pub(super) fn spawn(mut cmd: Command) -> Result<Self> {
        use std::os::unix::process::CommandExt;
        cmd.process_group(0);
        let child = cmd.spawn().map_err(|_| Error::Model)?;
        Ok(Self { child: Some(child) })
    }

    #[cfg(windows)]
    pub(super) fn spawn(cmd: Command) -> Result<Self> {
        use process_wrap::std::{CommandWrap, CreationFlags, JobObject};
        let mut wrap = CommandWrap::from(cmd);
        wrap.wrap(CreationFlags(CREATE_NO_WINDOW)).wrap(JobObject);
        let child = wrap.spawn().map_err(|_| Error::Model)?;
        Ok(Self { child: Some(child) })
    }

    #[cfg(not(any(unix, windows)))]
    pub(super) fn spawn(mut cmd: Command) -> Result<Self> {
        let child = cmd.spawn().map_err(|_| Error::Model)?;
        Ok(Self { child: Some(child) })
    }

    pub(super) fn take_stdin(&mut self) -> Option<ChildStdin> {
        #[cfg(windows)]
        {
            self.child.as_mut()?.stdin().take()
        }
        #[cfg(not(windows))]
        {
            self.child.as_mut()?.stdin.take()
        }
    }

    pub(super) fn take_stdout(&mut self) -> Option<ChildStdout> {
        #[cfg(windows)]
        {
            self.child.as_mut()?.stdout().take()
        }
        #[cfg(not(windows))]
        {
            self.child.as_mut()?.stdout.take()
        }
    }

    pub(super) fn try_wait(&mut self) -> std::io::Result<Option<ExitStatus>> {
        let Some(child) = self.child.as_mut() else {
            return Err(std::io::Error::other("child already reaped"));
        };
        #[cfg(windows)]
        {
            // Poll the underlying process handle directly; process-wrap's
            // JobObjectChild::try_wait consumes completion-port packets.
            child.inner_mut().try_wait()
        }
        #[cfg(not(windows))]
        {
            child.try_wait()
        }
    }

    pub(super) fn kill_now(&mut self) {
        let Some(mut child) = self.child.take() else {
            return;
        };
        #[cfg(unix)]
        {
            if let Ok(raw) = i32::try_from(child.id())
                && let Some(pid) = rustix::process::Pid::from_raw(raw)
            {
                let _ = rustix::process::kill_process_group(pid, rustix::process::Signal::KILL);
            }
            let _ = child.kill();
            let _ = child.wait();
        }
        #[cfg(windows)]
        {
            let _ = child.start_kill();
            let _ = child.inner_mut().wait();
        }
        #[cfg(not(any(unix, windows)))]
        {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

impl Drop for ChildGuard {
    fn drop(&mut self) {
        self.kill_now();
    }
}

/// Writes `bytes` to `stdin` and closes it, aborting and killing `child` if
/// the pipe stalls past `deadline`.
pub(super) fn write_all_and_close(
    mut stdin: ChildStdin,
    bytes: Vec<u8>,
    deadline: Instant,
    child: &mut ChildGuard,
) -> Result<()> {
    let (tx, rx) = mpsc::sync_channel::<std::io::Result<()>>(1);
    thread::spawn(move || {
        let res = stdin.write_all(&bytes).and_then(|()| stdin.flush());
        drop(stdin);
        let _ = tx.send(res);
    });
    let remaining = deadline.saturating_duration_since(Instant::now());
    match rx.recv_timeout(remaining) {
        Ok(Ok(())) => Ok(()),
        Ok(Err(_)) | Err(RecvTimeoutError::Disconnected) | Err(RecvTimeoutError::Timeout) => {
            child.kill_now();
            Err(Error::Model)
        }
    }
}

type WriteRequest = (Vec<u8>, mpsc::SyncSender<std::io::Result<()>>);

/// Asynchronous line writer for ACP JSON-RPC messages whose writes obey the
/// turn's shared wall-clock deadline instead of blocking indefinitely when an
/// agent stops reading stdin.
pub(super) struct DeadlineWriter {
    tx: Option<mpsc::SyncSender<WriteRequest>>,
}

impl DeadlineWriter {
    pub(super) fn new(mut stdin: ChildStdin) -> Self {
        let (tx, rx) = mpsc::sync_channel::<WriteRequest>(1);
        thread::spawn(move || {
            while let Ok((bytes, ack)) = rx.recv() {
                let res = stdin.write_all(&bytes).and_then(|()| stdin.flush());
                let failed = res.is_err();
                let _ = ack.send(res);
                if failed {
                    break;
                }
            }
            drop(stdin);
        });
        Self { tx: Some(tx) }
    }

    pub(super) fn write_line(
        &self,
        mut bytes: Vec<u8>,
        deadline: Instant,
        child: &mut ChildGuard,
    ) -> Result<()> {
        bytes.push(b'\n');
        let Some(tx) = &self.tx else {
            return Err(Error::Model);
        };
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            child.kill_now();
            return Err(Error::Model);
        }
        let (ack_tx, ack_rx) = mpsc::sync_channel(1);
        if tx.send((bytes, ack_tx)).is_err() {
            child.kill_now();
            return Err(Error::Model);
        }
        let remaining = deadline.saturating_duration_since(Instant::now());
        match ack_rx.recv_timeout(remaining) {
            Ok(Ok(())) => Ok(()),
            Ok(Err(_)) | Err(RecvTimeoutError::Disconnected) | Err(RecvTimeoutError::Timeout) => {
                child.kill_now();
                Err(Error::Model)
            }
        }
    }

    pub(super) fn close(&mut self) {
        self.tx = None;
    }
}

pub(super) fn wait_until(child: &mut ChildGuard, deadline: Instant) -> Result<ExitStatus> {
    loop {
        match child.try_wait() {
            Ok(Some(status)) => return Ok(status),
            Ok(None) => {
                if Instant::now() >= deadline {
                    child.kill_now();
                    return Err(Error::Model);
                }
                thread::sleep(Duration::from_millis(25));
            }
            Err(_) => {
                child.kill_now();
                return Err(Error::Model);
            }
        }
    }
}
