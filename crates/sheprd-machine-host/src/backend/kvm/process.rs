//! QEMU and optional `swtpm` process supervision and private `0700` runtime
//! socket directory management on Linux.
#![allow(unsafe_code)]

use super::{
    args::{LaunchSpec, RuntimePaths},
    swtpm::SwtpmProcess,
};
use crate::{Error, Name, Result};
use std::{
    fs,
    io::Read as _,
    os::unix::{fs::PermissionsExt as _, process::CommandExt as _},
    path::{Path, PathBuf},
    process::{Child, Stdio},
    sync::{Arc, Mutex, mpsc},
    thread,
};

/// Creates a private `0700` runtime directory for `name`'s Unix sockets.
pub fn prepare_runtime(name: &Name, folder: &Path) -> Result<RuntimePaths> {
    let base = std::env::var_os("XDG_RUNTIME_DIR")
        .map(PathBuf::from)
        .filter(|path| path.is_dir())
        .map(|runtime| runtime.join("sheprd").join("machines").join(name.as_str()))
        .unwrap_or_else(|| folder.join("run"));

    fs::create_dir_all(&base).map_err(|source| Error::Write {
        path: base.clone(),
        source,
    })?;
    fs::set_permissions(&base, fs::Permissions::from_mode(0o700)).map_err(|source| {
        Error::Write {
            path: base.clone(),
            source,
        }
    })?;

    let qmp_sock = base.join("qmp.sock");
    let display_sock = base.join("display.sock");
    let agent_sock = base.join("agent.sock");
    let swtpm_sock = base.join("swtpm.sock");
    for stale in [&qmp_sock, &display_sock, &agent_sock, &swtpm_sock] {
        let _ = fs::remove_file(stale);
    }

    Ok(RuntimePaths {
        dir: base,
        qmp_sock,
        display_sock,
        agent_sock,
        swtpm_sock,
    })
}

/// Running QEMU child process paired with any sibling `swtpm` process.
pub struct QemuProcess {
    child: Arc<Mutex<Option<Child>>>,
    swtpm: Arc<Mutex<Option<SwtpmProcess>>>,
    stderr_tail: Arc<Mutex<String>>,
    runtime_dir: PathBuf,
}

impl QemuProcess {
    /// Launches optional `swtpm` and then QEMU for `spec`.
    ///
    /// Both children are spawned from a dedicated supervisor thread that stays
    /// alive reading QEMU's stderr pipe until QEMU exits, so Linux's
    /// `PR_SET_PDEATHSIG(SIGTERM)` never fires early when a thread-pool worker
    /// exits, yet still terminates QEMU and `swtpm` if Sheprd crashes.
    pub fn spawn(
        spec: &LaunchSpec,
        swtpm_bin: Option<&Path>,
        runtime: &RuntimePaths,
    ) -> Result<Self> {
        let needs_swtpm = spec.needs_swtpm;
        let swtpm_bin = swtpm_bin.map(Path::to_path_buf);
        let swtpm_state_dir = spec.swtpm_state_dir.clone();
        let swtpm_sock = runtime.swtpm_sock.clone();
        let qemu_binary = spec.qemu_binary.clone();
        let qemu_args = spec.args.clone();
        let stderr_tail = Arc::new(Mutex::new(String::new()));
        let tail = stderr_tail.clone();
        let (tx, rx) = mpsc::sync_channel::<Result<(Child, Option<SwtpmProcess>)>>(1);

        thread::Builder::new()
            .name("sheprd-qemu-supervisor".to_owned())
            .spawn(move || {
                let swtpm = if needs_swtpm {
                    let Some(bin) = swtpm_bin.as_deref() else {
                        let _ = tx.send(Err(Error::Framework(
                            "swtpm is required for this VM but was not found".to_owned(),
                        )));
                        return;
                    };
                    match SwtpmProcess::spawn(bin, &swtpm_state_dir, &swtpm_sock) {
                        Ok(proc) => Some(proc),
                        Err(error) => {
                            let _ = tx.send(Err(error));
                            return;
                        }
                    }
                } else {
                    None
                };

                let mut cmd = sheprd_client::new_command(&qemu_binary);
                cmd.args(&qemu_args)
                    .stdin(Stdio::null())
                    .stdout(Stdio::null())
                    .stderr(Stdio::piped());
                // SAFETY: `set_parent_process_death_signal` calls `prctl(PR_SET_PDEATHSIG, SIGTERM)`,
                // which is async-signal-safe and ensures QEMU exits if this supervisor thread
                // (or the Sheprd process) dies unexpectedly.
                unsafe {
                    cmd.pre_exec(|| {
                        let _ = rustix::process::set_parent_process_death_signal(Some(
                            rustix::process::Signal::TERM,
                        ));
                        Ok(())
                    });
                }
                let mut child = match cmd.spawn() {
                    Ok(child) => child,
                    Err(source) => {
                        let _ = tx.send(Err(Error::Framework(format!(
                            "cannot start {}: {source}",
                            qemu_binary.display()
                        ))));
                        return;
                    }
                };

                let stderr = child.stderr.take();
                if tx.send(Ok((child, swtpm))).is_err() {
                    return;
                }

                if let Some(mut stderr) = stderr {
                    let mut buf = [0u8; 4096];
                    while let Ok(n) = stderr.read(&mut buf) {
                        if n == 0 {
                            break;
                        }
                        let chunk = String::from_utf8_lossy(&buf[..n]);
                        if let Ok(mut guard) = tail.lock() {
                            guard.push_str(&chunk);
                            if guard.len() > 8192 {
                                let trim = guard.len() - 8192;
                                let at = (trim..guard.len())
                                    .find(|&idx| guard.is_char_boundary(idx))
                                    .unwrap_or(guard.len());
                                guard.drain(..at);
                            }
                        }
                    }
                }
            })
            .map_err(|source| {
                Error::Framework(format!("cannot spawn QEMU supervisor thread: {source}"))
            })?;

        let (child, swtpm) = rx.recv().map_err(|_| {
            Error::Framework("QEMU supervisor thread exited before spawning".to_owned())
        })??;

        Ok(Self {
            child: Arc::new(Mutex::new(Some(child))),
            swtpm: Arc::new(Mutex::new(swtpm)),
            stderr_tail,
            runtime_dir: runtime.dir.clone(),
        })
    }

    /// Last captured stderr lines from QEMU for diagnostics.
    pub fn stderr_summary(&self) -> String {
        self.stderr_tail
            .lock()
            .map(|guard| guard.trim().to_owned())
            .unwrap_or_default()
    }

    /// Checks whether QEMU has already exited early.
    pub fn try_exit_status(&self) -> Option<String> {
        let mut guard = self.child.lock().ok()?;
        let child = guard.as_mut()?;
        match child.try_wait() {
            Ok(Some(status)) => {
                let stderr = self.stderr_summary();
                if stderr.is_empty() {
                    Some(format!("QEMU exited with {status}"))
                } else {
                    Some(format!("QEMU exited with {status}: {stderr}"))
                }
            }
            _ => None,
        }
    }

    /// Forcefully terminates QEMU and any sibling `swtpm`, reaping children and
    /// removing transient socket files.
    pub fn force_stop(&self) {
        if let Ok(mut guard) = self.child.lock()
            && let Some(mut child) = guard.take()
        {
            let _ = child.kill();
            let _ = child.wait();
        }
        if let Ok(mut guard) = self.swtpm.lock()
            && let Some(mut swtpm) = guard.take()
        {
            swtpm.stop();
        }
        let _ = fs::remove_dir_all(&self.runtime_dir);
    }

    /// Reaps QEMU after a graceful shutdown, falling back to `SIGKILL` after a
    /// short grace window if QEMU stays alive (for example, a Custom VM started
    /// with `-no-shutdown` that pauses after emitting QMP `SHUTDOWN`).
    pub fn wait_stopped(&self) {
        if let Ok(mut guard) = self.child.lock()
            && let Some(mut child) = guard.take()
        {
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
            loop {
                match child.try_wait() {
                    Ok(Some(_)) => break,
                    Ok(None) if std::time::Instant::now() < deadline => {
                        thread::sleep(std::time::Duration::from_millis(25));
                    }
                    _ => {
                        let _ = child.kill();
                        let _ = child.wait();
                        break;
                    }
                }
            }
        }
        if let Ok(mut guard) = self.swtpm.lock()
            && let Some(mut swtpm) = guard.take()
        {
            swtpm.stop();
        }
        let _ = fs::remove_dir_all(&self.runtime_dir);
    }
}

impl Drop for QemuProcess {
    fn drop(&mut self) {
        self.force_stop();
    }
}
