//! Single-instance lock (`daemon.lock`), runtime info (`daemon.json`), and
//! signal helpers.

use std::{
    fs::{self, File, OpenOptions, TryLockError},
    io::{self, Write},
    path::Path,
};

use sheprd_daemon::paths::DaemonInfo;

use super::{Error, Result};

/// Exclusive process lock on `daemon.lock`. Released automatically on drop.
#[derive(Debug)]
pub(crate) struct DaemonLock {
    file: File,
}

impl Drop for DaemonLock {
    fn drop(&mut self) {
        // Explicitly unlock before closing so a detached child spawned briefly
        // before exec never keeps the flock alive past daemon shutdown.
        let _ = self.file.unlock();
    }
}

impl DaemonLock {
    /// Acquires the exclusive non-blocking lock on `lock_path`, returning
    /// [`Error::AlreadyRunning`] if another daemon holds it.
    pub(crate) fn acquire(lock_path: &Path, info_path: &Path) -> Result<Self> {
        sheprd_client::private_file::prepare(lock_path)?;
        let file = OpenOptions::new().read(true).write(true).open(lock_path)?;
        match file.try_lock() {
            Ok(()) => Ok(Self { file }),
            Err(TryLockError::WouldBlock) => {
                let pid = read_info(info_path).ok().flatten().map(|info| info.pid);
                Err(Error::AlreadyRunning { pid })
            }
            Err(TryLockError::Error(error)) => Err(Error::Io(error)),
        }
    }
}

/// Atomically writes `info` to `path` with private file permissions.
pub(crate) fn write_info(path: &Path, info: &DaemonInfo) -> Result<()> {
    sheprd_client::private_file::prepare(path)?;
    let bytes = serde_json::to_vec_pretty(info).map_err(sheprd_daemon::Error::from)?;
    let tmp = path.with_extension(format!("json.tmp.{}", std::process::id()));
    let mut options = OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    let write_res = options
        .open(&tmp)
        .and_then(|mut file| {
            file.write_all(&bytes)?;
            file.sync_all()
        })
        .and_then(|()| fs::rename(&tmp, path));
    if write_res.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    write_res?;
    Ok(())
}

/// Reads `daemon.json` if present, or returns `Ok(None)` when missing.
pub(crate) fn read_info(path: &Path) -> Result<Option<DaemonInfo>> {
    match fs::read(path) {
        Ok(bytes) => {
            let info: DaemonInfo =
                serde_json::from_slice(&bytes).map_err(sheprd_daemon::Error::from)?;
            Ok(Some(info))
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(Error::Io(error)),
    }
}

/// Best-effort removal of `daemon.json` during clean daemon exit.
pub(crate) fn remove_info(path: &Path) {
    let _ = fs::remove_file(path);
}

/// Sends `SIGTERM` to `pid` on Unix; returns an error on unsupported platforms.
#[cfg(unix)]
pub(crate) fn send_sigterm(pid: u32) -> Result<()> {
    let raw = i32::try_from(pid).map_err(|_| Error::NotRunning)?;
    let pid = rustix::process::Pid::from_raw(raw).ok_or(Error::NotRunning)?;
    rustix::process::kill_process(pid, rustix::process::Signal::TERM)
        .map_err(|err| Error::Io(io::Error::from(err)))
}
