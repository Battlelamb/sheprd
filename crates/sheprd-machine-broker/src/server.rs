//! Local Unix domain socket server for `sheprd-machine-broker`.
//!
//! Creates a `0700` parent directory and a `0600` socket file, refuses to
//! displace an already-running broker, bounds concurrent client connections,
//! and runs a background reaper thread to clean up expired leases and
//! disposable clones.

use crate::{Error, Result, backend::Backend, engine::BrokerEngine};
use std::{
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    thread::JoinHandle,
};

#[cfg(unix)]
use sheprd_machine_broker_client::protocol::{
    ErrorCode, MAX_REQUEST_BYTES, MAX_RESPONSE_BYTES, Request, WireResponse, read_frame,
    write_frame,
};
#[cfg(unix)]
use std::{
    io::{self, Write},
    os::unix::{
        fs::PermissionsExt,
        net::{UnixListener, UnixStream},
    },
    sync::atomic::AtomicUsize,
    thread,
    time::{Duration, Instant},
};

#[cfg(unix)]
const MAX_CONNECTIONS: usize = 32;
#[cfg(unix)]
const IO_TIMEOUT: Duration = Duration::from_secs(10);
#[cfg(unix)]
const REAP_INTERVAL: Duration = Duration::from_secs(1);

/// Handle to a running broker socket server.
pub struct ServerHandle {
    path: PathBuf,
    shutdown: Arc<AtomicBool>,
    accept_thread: Option<JoinHandle<()>>,
    reaper_thread: Option<JoinHandle<()>>,
}

impl ServerHandle {
    pub fn socket_path(&self) -> &Path {
        &self.path
    }

    /// Signals the accept and reaper threads to exit, joins them, and removes
    /// the socket file.
    pub fn shutdown(mut self) {
        self.stop_inner();
    }

    fn stop_inner(&mut self) {
        self.shutdown.store(true, Ordering::SeqCst);
        #[cfg(unix)]
        {
            // Nudge the blocking accept() call so it observes `shutdown`.
            let _ = UnixStream::connect(&self.path);
        }
        if let Some(handle) = self.accept_thread.take() {
            let _ = handle.join();
        }
        if let Some(handle) = self.reaper_thread.take() {
            let _ = handle.join();
        }
        let _ = std::fs::remove_file(&self.path);
    }
}

impl Drop for ServerHandle {
    fn drop(&mut self) {
        self.stop_inner();
    }
}

/// Starts listening on Unix socket `path` and serving `engine`.
#[cfg(unix)]
pub fn serve_on<B: Backend + 'static>(
    path: impl AsRef<Path>,
    engine: Arc<BrokerEngine<B>>,
) -> Result<ServerHandle> {
    let path = path.as_ref().to_owned();
    let listener = bind_private_socket(&path)?;
    let shutdown = Arc::new(AtomicBool::new(false));

    let reaper_shutdown = Arc::clone(&shutdown);
    let reaper_engine = Arc::clone(&engine);
    let reaper_thread = thread::Builder::new()
        .name("machine-broker-reaper".into())
        .spawn(move || {
            while !reaper_shutdown.load(Ordering::SeqCst) {
                thread::sleep(REAP_INTERVAL);
                if reaper_shutdown.load(Ordering::SeqCst) {
                    break;
                }
                let deleted = reaper_engine.reap_expired(Instant::now());
                for machine in deleted {
                    tracing::info!(%machine, "Reaped expired disposable VM clone");
                }
            }
        })?;

    let accept_shutdown = Arc::clone(&shutdown);
    let accept_thread = thread::Builder::new()
        .name("machine-broker-accept".into())
        .spawn(move || {
            let open = Arc::new(AtomicUsize::new(0));
            loop {
                let stream = match listener.accept() {
                    Ok((stream, _)) => stream,
                    Err(error) => {
                        if accept_shutdown.load(Ordering::SeqCst) {
                            break;
                        }
                        tracing::debug!(%error, "Broker socket accept failed");
                        continue;
                    }
                };
                if accept_shutdown.load(Ordering::SeqCst) {
                    break;
                }
                let previous = open.fetch_add(1, Ordering::AcqRel);
                if previous >= MAX_CONNECTIONS {
                    open.fetch_sub(1, Ordering::AcqRel);
                    let mut writer = UnixWriter {
                        stream: &stream,
                        timeout: IO_TIMEOUT,
                    };
                    let _ = write_frame(
                        &mut writer,
                        &WireResponse::error(ErrorCode::Busy, "too many broker connections"),
                        MAX_RESPONSE_BYTES,
                    );
                    continue;
                }
                let conn_engine = Arc::clone(&engine);
                let conn_open = Arc::clone(&open);
                let conn_shutdown = Arc::clone(&accept_shutdown);
                let spawned = thread::Builder::new()
                    .name("machine-broker-client".into())
                    .spawn(move || {
                        serve_connection(stream, &conn_engine, &conn_shutdown);
                        conn_open.fetch_sub(1, Ordering::AcqRel);
                    });
                if spawned.is_err() {
                    open.fetch_sub(1, Ordering::AcqRel);
                }
            }
        })?;

    Ok(ServerHandle {
        path,
        shutdown,
        accept_thread: Some(accept_thread),
        reaper_thread: Some(reaper_thread),
    })
}

#[cfg(not(unix))]
pub fn serve_on<B: Backend + 'static>(
    _path: impl AsRef<Path>,
    _engine: Arc<BrokerEngine<B>>,
) -> Result<ServerHandle> {
    Err(Error::Unsupported(
        "machine broker local socket server is only supported on Unix".into(),
    ))
}

#[cfg(unix)]
fn bind_private_socket(path: &Path) -> Result<UnixListener> {
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        if parent.exists() {
            let meta = std::fs::metadata(parent)?;
            if !meta.is_dir() {
                return Err(Error::InvalidRequest(format!(
                    "socket parent {} is not a directory",
                    parent.display()
                )));
            }
            let mode = meta.permissions().mode();
            // Refuse group- or world-writable parents without the sticky bit
            // (unlike /tmp), without mutating permissions of existing dirs.
            if (mode & 0o022) != 0 && (mode & 0o1000) == 0 {
                return Err(Error::InvalidRequest(format!(
                    "socket parent {} is group- or world-writable without sticky bit",
                    parent.display()
                )));
            }
        } else {
            std::fs::create_dir_all(parent)?;
            std::fs::set_permissions(parent, std::fs::Permissions::from_mode(0o700))?;
        }
    }
    let listener = match UnixListener::bind(path) {
        Ok(listener) => listener,
        Err(error) if error.kind() == io::ErrorKind::AddrInUse => {
            if UnixStream::connect(path).is_ok() {
                return Err(Error::SocketInUse {
                    path: path.to_owned(),
                });
            }
            std::fs::remove_file(path)?;
            UnixListener::bind(path)?
        }
        Err(error) => return Err(error.into()),
    };
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))?;
    Ok(listener)
}

#[cfg(unix)]
fn serve_connection<B: Backend>(
    stream: UnixStream,
    engine: &BrokerEngine<B>,
    shutdown: &AtomicBool,
) {
    let _ = stream.set_write_timeout(Some(IO_TIMEOUT));
    // Persistent connection: read framed requests until clean EOF or protocol error.
    let _ = stream.set_read_timeout(None);
    let mut knows_paused = false;
    while !shutdown.load(Ordering::SeqCst) {
        let request: Request = match read_frame(&stream, MAX_REQUEST_BYTES) {
            Ok(request) => request,
            Err(sheprd_machine_broker_client::Error::Io(error))
                if matches!(
                    error.kind(),
                    io::ErrorKind::UnexpectedEof
                        | io::ErrorKind::ConnectionReset
                        | io::ErrorKind::BrokenPipe
                ) =>
            {
                break;
            }
            Err(error) => {
                let response = WireResponse::error(ErrorCode::InvalidRequest, error.to_string());
                let mut writer = UnixWriter {
                    stream: &stream,
                    timeout: IO_TIMEOUT,
                };
                let _ = write_frame(&mut writer, &response, MAX_RESPONSE_BYTES);
                break;
            }
        };

        if let Request::Hello {
            knows_paused: known,
            ..
        } = &request
        {
            knows_paused = *known;
        }
        let response = match engine.handle(request) {
            Ok(reply) => WireResponse::ok(reply),
            Err(error) => {
                let (code, message) = error.to_wire_for(knows_paused);
                WireResponse::error(code, message)
            }
        };
        let mut writer = UnixWriter {
            stream: &stream,
            timeout: IO_TIMEOUT,
        };
        if write_frame(&mut writer, &response, MAX_RESPONSE_BYTES).is_err() {
            break;
        }
    }
}

#[cfg(unix)]
struct UnixWriter<'a> {
    stream: &'a UnixStream,
    timeout: Duration,
}

#[cfg(unix)]
impl Write for UnixWriter<'_> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.stream.write(buf)
    }

    #[cfg(target_os = "macos")]
    fn write_all(&mut self, mut buf: &[u8]) -> io::Result<()> {
        self.stream.set_nonblocking(true)?;
        let start = Instant::now();
        let result = loop {
            if buf.is_empty() {
                break Ok(());
            }
            let left = self.timeout.saturating_sub(start.elapsed());
            if left.is_zero() {
                break Err(io::ErrorKind::TimedOut.into());
            }
            match self.stream.write(buf) {
                Ok(0) => break Err(io::ErrorKind::WriteZero.into()),
                Ok(n) => buf = &buf[n..],
                Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                    thread::sleep(left.min(Duration::from_millis(1)));
                }
                Err(error) => break Err(error),
            }
        };
        let _ = self.stream.set_nonblocking(false);
        result
    }

    fn flush(&mut self) -> io::Result<()> {
        let _ = self.timeout;
        self.stream.flush()
    }
}

#[cfg(all(test, unix))]
mod tests;
