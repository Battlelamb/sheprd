//! HTTPS connections for axum: a task accepts TCP connections and runs
//! each TLS handshake on its own task, with a deadline and a cap on
//! connections, so a slow or silent client never holds up the others.
//! A connection that opens with `crate::desktop::direct::MARKER` instead
//! goes to the direct tunnel handler, when there is one, under the same
//! cap and deadline.

use std::{
    io,
    net::{IpAddr, SocketAddr},
    pin::Pin,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};
use tokio::{
    net::{TcpListener, TcpStream},
    sync::{OwnedSemaphorePermit, Semaphore, mpsc},
};
use tokio_rustls::{TlsAcceptor, server::TlsStream};

#[cfg(test)]
mod tests;

/// Connections open at once.
const MAX_CONNECTIONS: usize = 256;
/// How long a handshake may take.
const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(10);
/// Finished handshakes waiting for axum.
const READY: usize = 64;
/// Pause after a failed `accept` (e.g. `EMFILE`) so the loop does not spin.
const ACCEPT_BACKOFF: Duration = Duration::from_millis(50);

/// Serves a direct tunnel connection, its marker read, until it ends.
pub(super) type Direct =
    Arc<dyn Fn(TcpStream) -> Pin<Box<dyn Future<Output = ()> + Send>> + Send + Sync>;

/// Clears the liveness flag when the accept loop returns or unwinds.
struct AliveGuard(Arc<AtomicBool>);

impl Drop for AliveGuard {
    fn drop(&mut self) {
        self.0.store(false, Ordering::Release);
    }
}

/// Binds `address:port`; every interface (`::`) also takes IPv4.
pub(super) fn bind(address: IpAddr, port: u16) -> io::Result<TcpListener> {
    let address = SocketAddr::new(address, port);
    let socket = socket2::Socket::new(
        socket2::Domain::for_address(address),
        socket2::Type::STREAM,
        Some(socket2::Protocol::TCP),
    )?;
    if address.is_ipv6() && address.ip().is_unspecified() {
        socket.set_only_v6(false)?;
    }
    socket.set_reuse_address(true)?;
    socket.set_nonblocking(true)?;
    socket.bind(&address.into())?;
    socket.listen(128)?;
    TcpListener::from_std(socket.into())
}

/// A TLS stream that keeps its connection's slot until it closes.
pub(super) struct Connection {
    stream: TlsStream<TcpStream>,
    _permit: OwnedSemaphorePermit,
}

pub(super) struct TlsListener {
    alive: Arc<AtomicBool>,
    ready: mpsc::Receiver<(Connection, SocketAddr)>,
    local: io::Result<SocketAddr>,
}

impl TlsListener {
    pub(super) fn alive(&self) -> Arc<AtomicBool> {
        Arc::clone(&self.alive)
    }

    /// Accepts on the listener `tcp` gives, at `local`: at once when the
    /// port was free, else once it frees (`super::port::wait`).
    pub(super) fn new(
        tcp: impl Future<Output = TcpListener> + Send + 'static,
        local: SocketAddr,
        config: Arc<rustls::ServerConfig>,
        resolver: Arc<crate::tls::Resolver>,
        direct: Option<Direct>,
    ) -> Self {
        let local = Ok(local);
        let (sender, ready) = mpsc::channel(READY);
        let slots = Arc::new(Semaphore::new(MAX_CONNECTIONS));
        let alive = Arc::new(AtomicBool::new(true));
        let task_alive = Arc::clone(&alive);
        tokio::spawn(async move {
            let _alive = AliveGuard(task_alive);
            let tcp = tcp.await;
            loop {
                let Ok(permit) = slots.clone().acquire_owned().await else {
                    return;
                };
                let (tcp, peer) = match tcp.accept().await {
                    Ok(accepted) => accepted,
                    Err(error) => {
                        tracing::warn!(%error, "HTTPS accept failed");
                        tokio::time::sleep(ACCEPT_BACKOFF).await;
                        continue;
                    }
                };
                let _ = tcp.set_nodelay(true);
                let Ok(address) = tcp.local_addr() else {
                    continue;
                };
                let mut selected = (*config).clone();
                selected.cert_resolver = resolver.at(address.ip());
                let (acceptor, sender) = (TlsAcceptor::from(Arc::new(selected)), sender.clone());
                let direct = direct.clone();
                tokio::spawn(async move {
                    let mut tcp = tcp;
                    if let Some(direct) = direct {
                        match tokio::time::timeout(HANDSHAKE_TIMEOUT, marked(&mut tcp)).await {
                            Ok(Ok(true)) => {
                                direct(tcp).await;
                                drop(permit);
                                return;
                            }
                            Ok(Ok(false)) => {}
                            Ok(Err(_)) | Err(_) => return,
                        }
                    }
                    let handshake =
                        tokio::time::timeout(HANDSHAKE_TIMEOUT, acceptor.accept(tcp)).await;
                    // A phone that does not trust the certificate shows up
                    // here, not as a request: say so in the log.
                    let stream = match handshake {
                        Ok(Ok(stream)) => stream,
                        Ok(Err(error)) => {
                            tracing::warn!(%peer, %error, "TLS handshake failed");
                            return;
                        }
                        Err(_) => {
                            tracing::warn!(%peer, "TLS handshake timed out");
                            return;
                        }
                    };
                    let connection = Connection {
                        stream,
                        _permit: permit,
                    };
                    let _ = sender.send((connection, peer)).await;
                });
            }
        });
        Self {
            alive,
            ready,
            local,
        }
    }
}

/// Whether `tcp` opens with the direct tunnel marker, which it then reads
/// past. Anything else is left unread for TLS. An error means the
/// connection opened like the marker and then broke from it, or closed.
async fn marked(tcp: &mut TcpStream) -> io::Result<bool> {
    use crate::desktop::direct::MARKER;
    use tokio::io::AsyncReadExt as _;
    let mut first = [0; 1];
    if tcp.peek(&mut first).await? == 0 || first[0] != MARKER[0] {
        return Ok(false);
    }
    let mut marker = [0; MARKER.len()];
    tcp.read_exact(&mut marker).await?;
    if marker == *MARKER {
        Ok(true)
    } else {
        Err(io::ErrorKind::InvalidData.into())
    }
}

impl axum::extract::connect_info::Connected<axum::serve::IncomingStream<'_, TlsListener>>
    for crate::web::Peer
{
    fn connect_info(stream: axum::serve::IncomingStream<'_, TlsListener>) -> Self {
        Self(*stream.remote_addr())
    }
}

impl axum::serve::Listener for TlsListener {
    type Io = Connection;
    type Addr = SocketAddr;

    async fn accept(&mut self) -> (Self::Io, Self::Addr) {
        loop {
            if let Some(ready) = self.ready.recv().await {
                return ready;
            }
            // The accept task ended; nothing more will come.
            std::future::pending::<()>().await;
        }
    }

    fn local_addr(&self) -> io::Result<Self::Addr> {
        match &self.local {
            Ok(address) => Ok(*address),
            Err(error) => Err(io::Error::new(error.kind(), error.to_string())),
        }
    }
}

impl tokio::io::AsyncRead for Connection {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
        buf: &mut tokio::io::ReadBuf<'_>,
    ) -> std::task::Poll<io::Result<()>> {
        Pin::new(&mut self.stream).poll_read(cx, buf)
    }
}

impl tokio::io::AsyncWrite for Connection {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
        buf: &[u8],
    ) -> std::task::Poll<io::Result<usize>> {
        Pin::new(&mut self.stream).poll_write(cx, buf)
    }

    fn poll_flush(
        mut self: Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<io::Result<()>> {
        Pin::new(&mut self.stream).poll_flush(cx)
    }

    fn poll_shutdown(
        mut self: Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<io::Result<()>> {
        Pin::new(&mut self.stream).poll_shutdown(cx)
    }
}
