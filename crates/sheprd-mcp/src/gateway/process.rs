//! A secret-bearing command holds a shared lease until its process group is
//! stopped. A settings writer signals every host (including standalone chats)
//! and waits for the leases to drain before reporting sign-out.
use super::{Config, Error, Result};
use sheprd_client::settings_files;
use std::{
    fs::{self, File},
    io,
    path::PathBuf,
    process::{ChildStdin, ChildStdout, Command},
    sync::mpsc,
    thread,
    time::{Duration, Instant},
};
use uuid::Uuid;

const POLL: Duration = Duration::from_millis(50);

impl Config {
    fn lease_paths(&self, id: Uuid) -> (PathBuf, PathBuf) {
        (
            self.directory.join(format!("mcp-{id}.lock")),
            self.directory.join(format!("mcp-{id}.stop")),
        )
    }

    // Both lease creation and revocation are serialized by mcp.lock.
    pub(super) fn lease(&self, id: Uuid) -> Result<Lease> {
        let (path, stop) = self.lease_paths(id);
        if stop.try_exists()? {
            return Err(Error::SignIn);
        }
        let lock = settings_files::open_lock(&path)?;
        lock.try_lock_shared().map_err(io::Error::from)?;
        Ok(Lease { stop, _lock: lock })
    }
    pub(super) fn stop_processes(&self, id: Uuid) -> Result<()> {
        let (path, stop) = self.lease_paths(id);
        if !path.try_exists()? && !stop.try_exists()? {
            return Ok(());
        }
        let lock = settings_files::open_lock(&path)?;
        settings_files::replace(&stop, "stop")?;
        let start = Instant::now();
        loop {
            match lock.try_lock() {
                Ok(()) => break,
                Err(fs::TryLockError::WouldBlock) if start.elapsed() < Duration::from_secs(2) => {
                    thread::sleep(POLL)
                }
                Err(fs::TryLockError::WouldBlock) => return Err(Error::Timeout),
                Err(fs::TryLockError::Error(e)) => return Err(e.into()),
            }
        }
        fs::remove_file(stop)?;
        drop(lock);
        fs::remove_file(path)?;
        Ok(())
    }
}

pub(super) struct Lease {
    stop: PathBuf,
    _lock: File,
}

#[cfg(unix)]
pub(super) struct Group(std::process::Child);
#[cfg(windows)]
pub(super) struct Group(Box<dyn process_wrap::std::ChildWrapper>);

impl Group {
    #[cfg(unix)]
    pub(super) fn spawn(mut cmd: Command) -> Result<Self> {
        use std::os::unix::process::CommandExt;
        Ok(Self(cmd.process_group(0).spawn()?))
    }
    #[cfg(windows)]
    pub(super) fn spawn(cmd: Command) -> Result<Self> {
        use process_wrap::std::{CommandWrap, CreationFlags, JobObject};
        let mut command = CommandWrap::from(cmd);
        command
            .wrap(CreationFlags(
                windows::Win32::System::Threading::CREATE_NO_WINDOW,
            ))
            .wrap(JobObject);
        Ok(Self(command.spawn()?))
    }
    pub(super) fn take_pipes(&mut self) -> Result<(ChildStdin, ChildStdout)> {
        #[cfg(unix)]
        let (input, output) = (self.0.stdin.take(), self.0.stdout.take());
        #[cfg(windows)]
        let (input, output) = (self.0.stdin().take(), self.0.stdout().take());
        Ok((input.ok_or(Error::Remote)?, output.ok_or(Error::Remote)?))
    }
    pub(super) fn supervise(self, lease: Option<Lease>) -> Result<Supervisor> {
        let Some(lease) = lease else {
            return Ok(Supervisor::Local { _group: self });
        };
        let (stop, rx) = mpsc::channel();
        let worker = thread::Builder::new()
            .name("mcp-secret-command".into())
            .spawn(move || {
                // The pipe worker can be blocked in either read or write. Keep
                // shutdown independent of it and fail closed on filesystem errors.
                while matches!(rx.recv_timeout(POLL), Err(mpsc::RecvTimeoutError::Timeout))
                    && matches!(lease.stop.try_exists(), Ok(false))
                {}
                drop(self);
                drop(lease);
            })?;
        Ok(Supervisor::Watched {
            stop,
            worker: Some(worker),
        })
    }
}
impl Drop for Group {
    fn drop(&mut self) {
        #[cfg(unix)]
        {
            use rustix::process::{Pid, Signal, kill_process_group};
            let _ = kill_process_group(Pid::from_child(&self.0), Signal::KILL);
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
        // ChildWrapper::kill terminates the job and waits for its members.
        #[cfg(windows)]
        let _ = self.0.kill();
    }
}
pub(super) enum Supervisor {
    Local {
        _group: Group,
    },
    Watched {
        stop: mpsc::Sender<()>,
        worker: Option<thread::JoinHandle<()>>,
    },
}
impl Supervisor {
    pub(super) fn stopped(&self) -> bool {
        matches!(self,Self::Watched{worker:Some(worker),..} if worker.is_finished())
    }
}
impl Drop for Supervisor {
    fn drop(&mut self) {
        if let Self::Watched { stop, worker } = self {
            let _ = stop.send(());
            if let Some(thread) = worker.take() {
                let _ = thread.join();
            }
        }
    }
}
