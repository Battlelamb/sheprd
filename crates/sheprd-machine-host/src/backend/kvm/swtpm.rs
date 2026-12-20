//! Per-VM `swtpm` TPM 2.0 emulator lifecycle for Windows 11 and TPM-enabled
//! Custom QEMU/KVM guests.
#![allow(unsafe_code)]

use crate::{Error, Result};
use std::{
    fs,
    os::unix::process::CommandExt as _,
    path::{Path, PathBuf},
    process::{Child, Stdio},
    thread,
    time::{Duration, Instant},
};

const START_TIMEOUT: Duration = Duration::from_secs(5);
const START_POLL: Duration = Duration::from_millis(20);

/// Running `swtpm` daemon attached to a single VM's `swtpm.sock`.
pub struct SwtpmProcess {
    child: Child,
    sock: PathBuf,
}

impl SwtpmProcess {
    /// Starts `swtpm socket --tpm2` backed by `state_dir` listening on `sock`.
    pub fn spawn(swtpm_bin: &Path, state_dir: &Path, sock: &Path) -> Result<Self> {
        fs::create_dir_all(state_dir).map_err(|source| Error::Write {
            path: state_dir.to_owned(),
            source,
        })?;
        let _ = fs::remove_file(sock);

        let mut cmd = sheprd_client::new_command(swtpm_bin);
        cmd.arg("socket")
            .arg("--tpm2")
            .arg("--tpmstate")
            .arg(format!("dir={}", state_dir.display()))
            .arg("--ctrl")
            .arg(format!("type=unixio,path={}", sock.display()))
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        // SAFETY: `set_parent_process_death_signal` calls `prctl(PR_SET_PDEATHSIG, SIGTERM)`,
        // which is async-signal-safe and ensures swtpm exits if Sheprd dies unexpectedly.
        unsafe {
            cmd.pre_exec(|| {
                let _ = rustix::process::set_parent_process_death_signal(Some(
                    rustix::process::Signal::TERM,
                ));
                Ok(())
            });
        }
        let mut child = cmd
            .spawn()
            .map_err(|source| Error::Framework(format!("cannot start swtpm: {source}")))?;

        let deadline = Instant::now() + START_TIMEOUT;
        while !sock.exists() {
            if let Ok(Some(status)) = child.try_wait() {
                return Err(Error::Framework(format!(
                    "swtpm exited early with status {status}"
                )));
            }
            if Instant::now() >= deadline {
                let _ = child.kill();
                let _ = child.wait();
                return Err(Error::Framework(
                    "swtpm did not create its control socket in time".to_owned(),
                ));
            }
            thread::sleep(START_POLL);
        }

        Ok(Self {
            child,
            sock: sock.to_owned(),
        })
    }

    /// Stops `swtpm` and removes its socket file.
    pub fn stop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        let _ = fs::remove_file(&self.sock);
    }
}

impl Drop for SwtpmProcess {
    fn drop(&mut self) {
        self.stop();
    }
}
