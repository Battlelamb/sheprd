//! The VM endpoint speaks HTTP. Host requests must complete TLS before any
//! headers can be parsed. Bound every socket read, including partial records
//! during the handshake, by the same absolute deadline.
use super::{WRITE_TIMEOUT, host::Bridge};
use std::{
    io::{self, Read, Write},
    net::TcpStream,
    time::{Duration, Instant},
};

pub(super) struct Socket {
    tcp: TcpStream,
    deadline: Instant,
}

impl Read for Socket {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let left = self.deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Err(io::ErrorKind::TimedOut.into());
        }
        self.tcp.set_read_timeout(Some(left))?;
        self.tcp.read(buf)
    }
}

impl Write for Socket {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.tcp.write(buf)
    }
    fn flush(&mut self) -> io::Result<()> {
        self.tcp.flush()
    }
}

pub(super) enum Connection {
    Vm(Socket),
    #[cfg(target_os = "macos")]
    Host(Box<rustls::StreamOwned<rustls::ServerConnection, Socket>>),
}

impl Connection {
    pub(super) fn new(
        tcp: TcpStream,
        host: Option<&Bridge>,
        timeout: Duration,
    ) -> io::Result<Self> {
        tcp.set_write_timeout(Some(WRITE_TIMEOUT))?;
        let socket = Socket {
            tcp,
            deadline: Instant::now() + timeout,
        };
        match host {
            None => Ok(Self::Vm(socket)),
            #[cfg(target_os = "macos")]
            Some(bridge) => {
                let server =
                    rustls::ServerConnection::new(bridge.tls.clone()).map_err(io::Error::other)?;
                Ok(Self::Host(Box::new(rustls::StreamOwned::new(
                    server, socket,
                ))))
            }
            #[cfg(not(target_os = "macos"))]
            Some(_) => Err(io::ErrorKind::Unsupported.into()),
        }
    }

    pub(super) fn viewer(&mut self) -> Option<&mut TcpStream> {
        match self {
            Self::Vm(socket) => Some(&mut socket.tcp),
            #[cfg(target_os = "macos")]
            Self::Host(_) => None,
        }
    }
}

impl Read for Connection {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        match self {
            Self::Vm(socket) => socket.read(buf),
            #[cfg(target_os = "macos")]
            Self::Host(stream) => stream.read(buf),
        }
    }
}

impl Write for Connection {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        match self {
            Self::Vm(socket) => socket.write(buf),
            #[cfg(target_os = "macos")]
            Self::Host(stream) => stream.write(buf),
        }
    }
    fn flush(&mut self) -> io::Result<()> {
        match self {
            Self::Vm(socket) => socket.flush(),
            #[cfg(target_os = "macos")]
            Self::Host(stream) => stream.flush(),
        }
    }
}

#[cfg(target_os = "macos")]
impl Drop for Connection {
    fn drop(&mut self) {
        if let Self::Host(stream) = self {
            stream.conn.send_close_notify();
            let _ = stream.conn.write_tls(&mut stream.sock);
        }
    }
}
