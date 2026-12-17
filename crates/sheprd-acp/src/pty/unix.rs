//! Safe Unix [`PtyHost`] built on `rustix` (`openpt`/`grantpt`/`unlockpt`/
//! `ptsname`, `tcsetwinsize`, `tcgetpgrp`, `setsid`, `ioctl_tiocsctty`) with
//! zero `unsafe`.

use std::{
    ffi::OsString,
    fs::File,
    io::{self, Read, Write},
    os::unix::process::{CommandExt, ExitStatusExt},
    path::PathBuf,
    process::{Child, ExitCode, ExitStatus, Stdio},
};

use rustix::{
    fs::{Mode, OFlags},
    io::{FdFlags, fcntl_setfd},
    process::{Pid, Signal, ioctl_tiocsctty, kill_process_group, setsid},
    pty::OpenptFlags,
    termios::{Winsize, tcgetpgrp, tcsetwinsize},
};
use sheprd_daemon::holder_protocol::Process;

use super::{
    Error, Result,
    host::{
        DEFAULT_TERM, PtyExitStatus, PtyHost, PtySpawnConfig, default_login_shell,
        normalize_dimensions, resolve_osc7577_token,
    },
};

/// Exit status when the exec shim cannot start the target program (matching POSIX shells).
const NOT_STARTED: u8 = 127;

/// Unix pseudo-terminal host owning the master descriptor and child handle.
pub(crate) struct UnixPtyHost {
    child: Child,
    exit_status: Option<PtyExitStatus>,
    master: File,
    osc7577_token: String,
    pid: u32,
}

/// Blocking reader over the PTY master fd that maps Unix `EIO` (all slave
/// descriptors closed) to clean EOF (`Ok(0)`).
struct UnixPtyReader(File);

impl Read for UnixPtyReader {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        loop {
            match self.0.read(buf) {
                Ok(n) => return Ok(n),
                Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
                Err(error) if is_pty_eof(&error) => return Ok(0),
                Err(error) => return Err(error),
            }
        }
    }
}

impl UnixPtyHost {
    /// Opens a fresh PTY pair, sets its initial window size, injects
    /// `OSC7577_TOKEN`, and spawns the configured command attached to the slave.
    pub(crate) fn spawn(config: PtySpawnConfig) -> Result<Self> {
        let (cols, rows) = normalize_dimensions(config.cols, config.rows);
        let (master, slave) = open_pty_pair(cols, rows, config.pixel_w, config.pixel_h)?;

        let argv = if config.argv.is_empty() {
            default_login_shell()
        } else {
            config.argv
        };
        let (program, args) = argv.split_first().ok_or_else(|| Error::Spawn {
            program: String::new(),
            source: io::Error::new(io::ErrorKind::InvalidInput, "empty PTY command"),
        })?;

        let token = resolve_osc7577_token(config.osc7577_token);
        let mut command = match &config.session_helper {
            Some(helper) => {
                let mut cmd = sheprd_client::new_command(helper);
                cmd.arg(super::EXEC_SUBCOMMAND)
                    .arg("--")
                    .arg(program)
                    .args(args);
                cmd
            }
            None => {
                let mut cmd = sheprd_client::new_command(program);
                cmd.args(args);
                // Put the child in its own process group when running without
                // the `pty-exec` session-leader shim (e.g. direct unit tests).
                cmd.process_group(0);
                cmd
            }
        };

        let has_term = config.env.iter().any(|(key, _)| key == "TERM")
            || std::env::var_os("TERM").is_some_and(|v| !v.is_empty());
        if !has_term {
            command.env("TERM", DEFAULT_TERM);
        }
        for (key, value) in &config.env {
            command.env(key, value);
        }
        // Always set after `config.env` so caller env entries cannot spoof the secret.
        command.env(crate::resume::TOKEN_ENV, &token);

        let slave_stdout = slave.try_clone()?;
        let slave_stderr = slave.try_clone()?;
        command
            .current_dir(&config.cwd)
            .stdin(Stdio::from(slave))
            .stdout(Stdio::from(slave_stdout))
            .stderr(Stdio::from(slave_stderr));

        let child = command.spawn().map_err(|source| Error::Spawn {
            program: program.clone(),
            source,
        })?;
        // Dropping `command` closes this process's copies of the slave fd so
        // the master observes EOF/EIO as soon as the child tree exits.
        drop(command);

        let pid = child.id();
        Ok(Self {
            child,
            exit_status: None,
            master,
            osc7577_token: token,
            pid,
        })
    }

    fn foreground_pid(&self) -> u32 {
        tcgetpgrp(&self.master)
            .ok()
            .and_then(|pid| u32::try_from(pid.as_raw_nonzero().get()).ok())
            .unwrap_or(self.pid)
    }

    fn child_group_pid(&self) -> Option<Pid> {
        i32::try_from(self.pid).ok().and_then(Pid::from_raw)
    }
}

impl PtyHost for UnixPtyHost {
    fn try_clone_reader(&self) -> Result<Box<dyn Read + Send>> {
        let dup = self.master.try_clone()?;
        Ok(Box::new(UnixPtyReader(dup)))
    }

    fn try_clone_writer(&self) -> Result<Box<dyn Write + Send>> {
        let dup = self.master.try_clone()?;
        Ok(Box::new(dup))
    }

    fn read_output(&mut self, buf: &mut [u8]) -> Result<usize> {
        loop {
            match self.master.read(buf) {
                Ok(n) => return Ok(n),
                Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
                Err(error) if is_pty_eof(&error) => return Ok(0),
                Err(error) => return Err(error.into()),
            }
        }
    }

    fn write_input(&mut self, bytes: &[u8]) -> Result<()> {
        self.master.write_all(bytes)?;
        Ok(())
    }

    fn resize(&self, cols: u16, rows: u16, pixel_w: u16, pixel_h: u16) -> Result<()> {
        let (cols, rows) = normalize_dimensions(cols, rows);
        tcsetwinsize(&self.master, winsize(cols, rows, pixel_w, pixel_h))
            .map_err(io::Error::from)?;
        Ok(())
    }

    fn signal(&self, sig: i32) -> Result<()> {
        let signal = Signal::from_named_raw(sig).ok_or(Error::InvalidSignal { sig })?;
        let target = tcgetpgrp(&self.master)
            .ok()
            .or_else(|| self.child_group_pid());
        if let Some(group) = target {
            match kill_process_group(group, signal) {
                Ok(()) | Err(rustix::io::Errno::SRCH) => {}
                Err(errno) => return Err(io::Error::from(errno).into()),
            }
        }
        Ok(())
    }

    fn kill(&mut self) -> Result<()> {
        if let Ok(group) = tcgetpgrp(&self.master) {
            let _ = kill_process_group(group, Signal::HUP);
            let _ = kill_process_group(group, Signal::KILL);
        }
        if let Some(group) = self.child_group_pid() {
            let _ = kill_process_group(group, Signal::HUP);
            let _ = kill_process_group(group, Signal::KILL);
        }
        match self.child.kill() {
            Ok(()) => {}
            Err(error) if error.kind() == io::ErrorKind::InvalidInput => {}
            Err(error) => return Err(error.into()),
        }
        Ok(())
    }

    fn foreground_cwd(&self) -> Option<PathBuf> {
        let fg_pid = self.foreground_pid();
        proc_cwd(fg_pid).or_else(|| (fg_pid != self.pid).then(|| proc_cwd(self.pid)).flatten())
    }

    fn foreground_process(&self) -> Option<Process> {
        let fg_pid = self.foreground_pid();
        proc_info(fg_pid).or_else(|| (fg_pid != self.pid).then(|| proc_info(self.pid)).flatten())
    }

    fn try_wait_exit(&mut self) -> Result<Option<PtyExitStatus>> {
        if let Some(status) = self.exit_status {
            return Ok(Some(status));
        }
        if let Some(status) = self.child.try_wait()? {
            let converted = exit_status_from(status);
            self.exit_status = Some(converted);
            return Ok(Some(converted));
        }
        Ok(None)
    }

    fn pid(&self) -> u32 {
        self.pid
    }

    fn osc7577_token(&self) -> &str {
        &self.osc7577_token
    }
}

/// Clears any `SIGINT`/`SIGTERM`/`SIGHUP` signal mask inherited from a parent
/// daemon's `sigwait` setup so spawned shells and chat workers receive stop
/// signals normally.
pub(crate) fn unblock_inherited_signals() {
    use nix::sys::signal::{SigSet, Signal};
    let mut signals = SigSet::empty();
    signals.add(Signal::SIGINT);
    signals.add(Signal::SIGTERM);
    signals.add(Signal::SIGHUP);
    let _ = signals.thread_unblock();
}

/// Detaches the current `pty-holder` process into its own Unix session so
/// killing or upgrading the parent daemon never signals or hangs up the holder.
pub(crate) fn detach_current_process() {
    unblock_inherited_signals();
    // `EPERM` only means this process is already a process-group/session leader.
    let _ = setsid();
}

/// Runs inside the `sheprd-acp pty-exec -- PROGRAM [ARGS...]` shim: creates a
/// fresh session, claims standard input (the PTY slave) as the controlling
/// terminal, and `exec`s the target command with zero `unsafe`.
pub(crate) fn exec_in_session(program: &OsString, args: &[OsString]) -> ExitCode {
    unblock_inherited_signals();
    if let Err(error) = establish_controlling_tty() {
        eprintln!("sheprd-acp: could not prepare PTY session: {error}");
        return ExitCode::from(NOT_STARTED);
    }
    let error = sheprd_client::new_command(program).args(args).exec();
    eprintln!(
        "sheprd-acp: could not start `{}`: {error}",
        program.to_string_lossy()
    );
    ExitCode::from(NOT_STARTED)
}

fn establish_controlling_tty() -> io::Result<()> {
    setsid()?;
    ioctl_tiocsctty(io::stdin())?;
    Ok(())
}

fn open_pty_pair(cols: u16, rows: u16, pixel_w: u16, pixel_h: u16) -> Result<(File, File)> {
    let master =
        rustix::pty::openpt(OpenptFlags::RDWR | OpenptFlags::NOCTTY).map_err(io::Error::from)?;
    // Prevent child shells and their descendants from inheriting the PTY master fd.
    fcntl_setfd(&master, FdFlags::CLOEXEC).map_err(io::Error::from)?;
    rustix::pty::grantpt(&master).map_err(io::Error::from)?;
    rustix::pty::unlockpt(&master).map_err(io::Error::from)?;
    let slave_path = rustix::pty::ptsname(&master, Vec::new()).map_err(io::Error::from)?;
    let slave = rustix::fs::open(
        slave_path.as_c_str(),
        OFlags::RDWR | OFlags::NOCTTY | OFlags::CLOEXEC,
        Mode::empty(),
    )
    .map_err(io::Error::from)?;
    tcsetwinsize(&master, winsize(cols, rows, pixel_w, pixel_h)).map_err(io::Error::from)?;
    Ok((File::from(master), File::from(slave)))
}

fn winsize(cols: u16, rows: u16, pixel_w: u16, pixel_h: u16) -> Winsize {
    Winsize {
        ws_row: rows,
        ws_col: cols,
        ws_xpixel: pixel_w,
        ws_ypixel: pixel_h,
    }
}

fn exit_status_from(status: ExitStatus) -> PtyExitStatus {
    PtyExitStatus {
        code: status.code(),
        signal: status.signal(),
    }
}

fn is_pty_eof(error: &io::Error) -> bool {
    error.raw_os_error() == Some(rustix::io::Errno::IO.raw_os_error())
}

#[cfg(target_os = "linux")]
fn proc_cwd(pid: u32) -> Option<PathBuf> {
    std::fs::read_link(format!("/proc/{pid}/cwd")).ok()
}

#[cfg(target_os = "linux")]
fn proc_info(pid: u32) -> Option<Process> {
    const MAX_CMDLINE_BYTES: u64 = 64 * 1024;
    let comm = std::fs::read_to_string(format!("/proc/{pid}/comm"))
        .ok()
        .map(|text| text.trim_end_matches(['\n', '\r']).to_owned())
        .filter(|text| !text.is_empty())?;
    let mut cmdline = Vec::new();
    if let Ok(file) = File::open(format!("/proc/{pid}/cmdline")) {
        let _ = file.take(MAX_CMDLINE_BYTES).read_to_end(&mut cmdline);
    }
    let argv: Vec<String> = cmdline
        .split(|byte| *byte == 0)
        .filter(|slice| !slice.is_empty())
        .map(|slice| String::from_utf8_lossy(slice).into_owned())
        .collect();
    Some(Process {
        argv,
        name: comm,
        pid,
    })
}

#[cfg(target_os = "macos")]
fn proc_cwd(pid: u32) -> Option<PathBuf> {
    use sysinfo::{Pid as SysPid, ProcessRefreshKind, ProcessesToUpdate, System, UpdateKind};
    let sys_pid = SysPid::from_u32(pid);
    let mut system = System::new();
    system.refresh_processes_specifics(
        ProcessesToUpdate::Some(&[sys_pid]),
        false,
        ProcessRefreshKind::nothing().with_cwd(UpdateKind::Always),
    );
    system.process(sys_pid)?.cwd().map(PathBuf::from)
}

#[cfg(target_os = "macos")]
fn proc_info(pid: u32) -> Option<Process> {
    use sysinfo::{Pid as SysPid, ProcessRefreshKind, ProcessesToUpdate, System, UpdateKind};
    let sys_pid = SysPid::from_u32(pid);
    let mut system = System::new();
    system.refresh_processes_specifics(
        ProcessesToUpdate::Some(&[sys_pid]),
        false,
        ProcessRefreshKind::nothing().with_cmd(UpdateKind::Always),
    );
    let process = system.process(sys_pid)?;
    let name = process.name().to_string_lossy().into_owned();
    let argv = process
        .cmd()
        .iter()
        .map(|arg| arg.to_string_lossy().into_owned())
        .collect();
    Some(Process { argv, name, pid })
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
fn proc_cwd(_pid: u32) -> Option<PathBuf> {
    None
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
fn proc_info(_pid: u32) -> Option<Process> {
    None
}
