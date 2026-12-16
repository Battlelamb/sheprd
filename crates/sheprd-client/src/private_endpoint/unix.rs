//! The Unix endpoint: a socket file in a private directory.

use std::{
    fs,
    io::{self, Read, Write},
    net::Shutdown,
    os::unix::{
        fs::PermissionsExt,
        net::{UnixListener, UnixStream},
    },
    path::Path,
    sync::Arc,
    time::Duration,
};

pub struct Listener(UnixListener);

impl Listener {
    /// Listens at `address`, making its directory private to the user. An
    /// existing file there is left alone and the bind fails.
    pub fn bind(address: &Path) -> io::Result<Self> {
        if let Some(parent) = address.parent() {
            fs::create_dir_all(parent)?;
            fs::set_permissions(parent, fs::Permissions::from_mode(0o700))?;
        }
        let listener = UnixListener::bind(address)?;
        fs::set_permissions(address, fs::Permissions::from_mode(0o600))?;
        Ok(Self(listener))
    }

    pub fn accept(&self) -> io::Result<Connection> {
        Ok(Connection(self.0.accept()?.0))
    }
}

pub(super) fn release(address: &Path) {
    let _ = fs::remove_file(address);
}

pub struct Connection(UnixStream);

impl Connection {
    /// Connects to `address`. A socket connects at once or not at all, so
    /// `timeout` only bounds a pipe on Windows.
    pub fn connect(address: &Path, _timeout: Duration) -> io::Result<Self> {
        Ok(Self(UnixStream::connect(address)?))
    }

    pub fn split(self) -> io::Result<(Reader, Writer, Closer)> {
        let stream = Arc::new(self.0);
        Ok((
            Reader(Arc::clone(&stream)),
            Writer(Arc::clone(&stream)),
            Closer(stream),
        ))
    }
}

pub struct Reader(Arc<UnixStream>);

impl Reader {
    /// Bounds each read; `None` waits as long as it takes.
    pub fn set_timeout(&mut self, timeout: Option<Duration>) -> io::Result<()> {
        self.0.set_read_timeout(timeout)
    }

    #[cfg(test)]
    pub(super) fn raw_fd(&self) -> std::os::fd::RawFd {
        std::os::fd::AsRawFd::as_raw_fd(self.0.as_ref())
    }
}

impl Read for Reader {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.0.as_ref().read(buf)
    }
}

pub struct Writer(Arc<UnixStream>);

impl Writer {
    /// Bounds each write; `None` waits as long as it takes.
    pub fn set_timeout(&mut self, timeout: Option<Duration>) -> io::Result<()> {
        self.0.set_write_timeout(timeout)
    }

    #[cfg(test)]
    pub(super) fn raw_fd(&self) -> std::os::fd::RawFd {
        std::os::fd::AsRawFd::as_raw_fd(self.0.as_ref())
    }
}

impl Write for Writer {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.0.as_ref().write(buf)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.0.as_ref().flush()
    }
}

pub struct Closer(Arc<UnixStream>);

impl Closer {
    /// Signal EOF while allowing replies to already written requests to drain.
    pub fn finish_writing(&self) {
        let _ = self.0.shutdown(Shutdown::Write);
    }

    /// Ends the connection both ways: the reader sees the end of the stream
    /// and further writes fail.
    pub fn close(&self) {
        let _ = self.0.shutdown(Shutdown::Both);
    }

    pub fn try_clone(&self) -> io::Result<Self> {
        Ok(Self(Arc::clone(&self.0)))
    }

    #[cfg(test)]
    pub(super) fn raw_fd(&self) -> std::os::fd::RawFd {
        std::os::fd::AsRawFd::as_raw_fd(self.0.as_ref())
    }
}
