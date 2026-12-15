//! The control channel on Unix: a socket file in the user's private state
//! directory, readable by the user alone.
use std::{
    io::{self, Read, Write},
    os::unix::{
        fs::PermissionsExt,
        net::{UnixListener, UnixStream},
    },
    path::{Path, PathBuf},
    time::Duration,
};

pub(super) fn address(state: &Path) -> crate::Result<PathBuf> {
    Ok(state.join("control.sock"))
}

pub(super) struct Listener(UnixListener);

impl Listener {
    /// Binds `path`, replacing a socket no process answers on. Another live
    /// server keeps its socket and this one does not start.
    pub(super) fn bind(path: &Path) -> crate::Result<Self> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
            std::fs::set_permissions(parent, std::fs::Permissions::from_mode(0o700))?;
        }
        let listener = match UnixListener::bind(path) {
            Ok(listener) => listener,
            Err(error) if error.kind() == io::ErrorKind::AddrInUse => {
                if UnixStream::connect(path).is_ok() {
                    return Err(crate::Error::SocketInUse {
                        path: path.to_owned(),
                    });
                }
                std::fs::remove_file(path)?;
                UnixListener::bind(path)?
            }
            Err(error) => return Err(error.into()),
        };
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))?;
        Ok(Self(listener))
    }

    pub(super) fn accept(&self) -> io::Result<Connection> {
        Ok(Connection(self.0.accept()?.0))
    }
}

/// Removes the socket file when the app quits.
pub(super) fn release(path: &Path) {
    let _ = std::fs::remove_file(path);
}

pub(super) struct Connection(UnixStream);

impl Connection {
    pub(super) fn prepare(&mut self, timeout: Duration) -> io::Result<()> {
        self.0.set_read_timeout(Some(timeout))?;
        self.0.set_write_timeout(Some(timeout))
    }

    /// Switches to nonblocking reads while the UI answers, so
    /// [`Self::peer_closed`] can look without waiting.
    pub(super) fn watch(&self, watching: bool) -> io::Result<()> {
        self.0.set_nonblocking(watching)
    }

    /// A request is one line only. EOF, another byte, or an I/O error ends
    /// it; WouldBlock means the peer is still waiting.
    pub(super) fn peer_closed(&self) -> bool {
        !matches!((&self.0).read(&mut [0]), Err(error) if matches!(error.kind(), io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted))
    }
}

impl Read for &Connection {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        (&self.0).read(buf)
    }
}

impl Write for &Connection {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        (&self.0).write(buf)
    }

    // On macOS a blocking send can fail with EBADF while waiting for
    // space after the first socket buffer (often 8192 bytes). Keep the
    // wait outside the kernel and resume only at the first unsent byte.
    #[cfg(target_os = "macos")]
    fn write_all(&mut self, buf: &[u8]) -> io::Result<()> {
        self.0.set_nonblocking(true)?;
        let result = send_frame(&self.0, buf, crate::socket::IO_TIMEOUT);
        self.0.set_nonblocking(false)?;
        result
    }

    fn flush(&mut self) -> io::Result<()> {
        (&self.0).flush()
    }
}

#[cfg(target_os = "macos")]
pub(super) fn send_frame(
    mut socket: &UnixStream,
    mut bytes: &[u8],
    timeout: Duration,
) -> io::Result<()> {
    let start = std::time::Instant::now();
    while !bytes.is_empty() {
        let left = timeout.saturating_sub(start.elapsed());
        if left.is_zero() {
            return Err(io::ErrorKind::TimedOut.into());
        }
        match socket.write(bytes) {
            Ok(0) => return Err(io::ErrorKind::WriteZero.into()),
            Ok(n) => bytes = &bytes[n..],
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                std::thread::sleep(left.min(Duration::from_millis(1)));
            }
            Err(error) => return Err(error),
        }
    }
    Ok(())
}

/// Connects to the server at `path`; `io_timeout` bounds sending.
pub(super) fn connect(
    path: &Path,
    io_timeout: Duration,
    read_timeout: Duration,
) -> crate::Result<Connection> {
    let stream = UnixStream::connect(path).map_err(|source| crate::Error::Unavailable {
        path: path.to_owned(),
        source,
    })?;
    stream.set_write_timeout(Some(io_timeout))?;
    stream.set_read_timeout(Some(read_timeout))?;
    Ok(Connection(stream))
}
