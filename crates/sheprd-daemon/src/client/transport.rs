//! Stream transport abstraction unifying local `private_endpoint` sockets and
//! remote `multiplex` v3 streams for [`crate::client::DaemonClient`].

use std::{
    io::{self, Read, Write},
    path::{Path, PathBuf},
    process::Stdio,
    sync::Arc,
    thread,
    time::{Duration, Instant},
};

use sheprd_chat_protocol::EndpointId;
use sheprd_client::private_endpoint::Connection;

use crate::{
    Error, Result,
    client::mux_v3::{MuxV3Client, MuxV3Stream, OpenTarget},
    paths::DaemonPaths,
    protocol::TerminalId,
};

const SOCKET_CONNECT_TIMEOUT: Duration = Duration::from_secs(3);
const AUTO_START_POLL: Duration = Duration::from_millis(25);

/// Split full-duplex byte stream with a thread-safe closer (either a local
/// `private_endpoint::Connection` or a [`MuxV3Stream`]).
pub struct ByteStream {
    pub reader: Box<dyn Read + Send>,
    pub writer: Box<dyn Write + Send>,
    pub closer: Arc<dyn Fn() + Send + Sync>,
}

impl ByteStream {
    pub fn from_connection(connection: Connection) -> Result<Self> {
        let (reader, writer, closer) = connection.split()?;
        Ok(Self {
            reader: Box::new(reader),
            writer: Box::new(writer),
            closer: Arc::new(move || closer.close()),
        })
    }

    pub fn from_mux_stream(stream: MuxV3Stream) -> Self {
        let reader = stream.clone();
        let writer = stream.clone();
        Self {
            reader: Box::new(reader),
            writer: Box::new(writer),
            closer: Arc::new(move || stream.close()),
        }
    }
}

/// Opens detached PTY holder or chat worker streams for a [`crate::client::DaemonClient`].
pub trait StreamOpener: Send + Sync {
    fn open_terminal(&self, id: &TerminalId) -> Result<ByteStream>;
    fn open_chat(&self, id: &EndpointId) -> Result<ByteStream>;
}

/// Opens local PTY holder and chat worker streams directly via `private_endpoint`.
pub(crate) struct LocalStreamOpener {
    paths: DaemonPaths,
}

impl LocalStreamOpener {
    pub(crate) fn new(paths: DaemonPaths) -> Self {
        Self { paths }
    }
}

impl StreamOpener for LocalStreamOpener {
    fn open_terminal(&self, id: &TerminalId) -> Result<ByteStream> {
        let path = self.paths.pty_socket_path(id)?;
        let connection = Connection::connect(&path, SOCKET_CONNECT_TIMEOUT)?;
        ByteStream::from_connection(connection)
    }

    fn open_chat(&self, id: &EndpointId) -> Result<ByteStream> {
        let path = sheprd_chat_protocol::endpoint_address(id).ok_or(Error::StateDirUnavailable)?;
        let connection = Connection::connect(&path, SOCKET_CONNECT_TIMEOUT)?;
        ByteStream::from_connection(connection)
    }
}

/// Opens remote PTY holder and chat worker streams through an active [`MuxV3Client`].
pub(crate) struct MuxStreamOpener {
    mux: Arc<MuxV3Client>,
}

impl MuxStreamOpener {
    pub(crate) fn new(mux: Arc<MuxV3Client>) -> Self {
        Self { mux }
    }
}

impl StreamOpener for MuxStreamOpener {
    fn open_terminal(&self, id: &TerminalId) -> Result<ByteStream> {
        let stream = self.mux.open(OpenTarget::Terminal(id.clone()))?;
        Ok(ByteStream::from_mux_stream(stream))
    }

    fn open_chat(&self, id: &EndpointId) -> Result<ByteStream> {
        let stream = self.mux.open(OpenTarget::Chat(id.clone()))?;
        Ok(ByteStream::from_mux_stream(stream))
    }
}

/// Connects to `paths.daemon_socket_path()`, auto-starting `sheprd-acp daemon serve`
/// when `auto_start` is true and no daemon is currently listening.
pub(crate) fn connect_local_daemon(
    paths: &DaemonPaths,
    auto_start: bool,
    binary: Option<&Path>,
    timeout: Duration,
) -> Result<ByteStream> {
    let socket_path = paths.daemon_socket_path()?;
    match Connection::connect(&socket_path, Duration::from_millis(300)) {
        Ok(connection) => return ByteStream::from_connection(connection),
        Err(error)
            if auto_start
                && matches!(
                    error.kind(),
                    io::ErrorKind::NotFound | io::ErrorKind::ConnectionRefused
                ) => {}
        Err(error) => return Err(error.into()),
    }

    spawn_detached_daemon(paths, binary)?;

    let deadline = Instant::now() + timeout;
    loop {
        match Connection::connect(&socket_path, Duration::from_millis(250)) {
            Ok(connection) => return ByteStream::from_connection(connection),
            Err(error)
                if matches!(
                    error.kind(),
                    io::ErrorKind::NotFound | io::ErrorKind::ConnectionRefused
                ) && Instant::now() < deadline =>
            {
                thread::sleep(AUTO_START_POLL);
            }
            Err(error) => return Err(error.into()),
        }
    }
}

fn spawn_detached_daemon(paths: &DaemonPaths, binary: Option<&Path>) -> Result<()> {
    let program: PathBuf = match binary {
        Some(path) => path.to_path_buf(),
        None => resolve_acp_binary(),
    };
    let mut command = sheprd_client::new_command(program);
    command
        .arg("daemon")
        .arg("serve")
        .arg("--state-dir")
        .arg(paths.root())
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    detach_child(&mut command);
    let _child = command.spawn()?;
    Ok(())
}

fn resolve_acp_binary() -> PathBuf {
    if let Ok(exe) = std::env::current_exe()
        && let Some(dir) = exe.parent()
    {
        let sibling = dir.join(if cfg!(windows) {
            "sheprd-acp.exe"
        } else {
            "sheprd-acp"
        });
        if sibling.is_file() {
            return sibling;
        }
    }
    PathBuf::from("sheprd-acp")
}

fn detach_child(command: &mut std::process::Command) {
    #[cfg(unix)]
    {
        std::os::unix::process::CommandExt::process_group(command, 0);
    }
    #[cfg(windows)]
    {
        const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
        const DETACHED_PROCESS: u32 = 0x0000_0008;
        std::os::windows::process::CommandExt::creation_flags(
            command,
            CREATE_NEW_PROCESS_GROUP | DETACHED_PROCESS,
        );
    }
}
