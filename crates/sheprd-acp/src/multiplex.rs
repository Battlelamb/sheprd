//! `sheprd-acp multiplex`: carries many client connections to this host's
//! chats over standard input and output at once, so Sheprd attaches every
//! chat on an SSH host through one channel rather than running `connect`
//! once per chat. Each stream the client opens names a chat's endpoint id
//! and is connected to it exactly as `connect` would: under this user's own
//! private directory, with its bytes passed through unread. The framing,
//! its limits, and its back-pressure are `sheprd_chat_protocol::mux`.

use std::{
    io::{self, Read, Write},
    path::PathBuf,
    thread,
    time::Duration,
};

use sheprd_chat_protocol::{
    EndpointId,
    mux::{CloseReason, MAX_STREAMS, Mux, Stream},
};
use sheprd_client::private_endpoint::Connection;
use sheprd_daemon::{paths::DaemonPaths, protocol::MULTIPLEX_V3};

use crate::Result;

pub(crate) mod v3;

/// Environment variable checked for `multiplex` v3 negotiation (falls back to
/// `sheprd_chat_protocol::mux::VERSION_ENV` for v1/v2 clients).
pub(crate) const CHAT_MUX_VERSION_ENV: &str = "SHEPRD_CHAT_MUX_VERSION";

/// Optional state-dir override when launching `multiplex` v3 against an isolated daemon.
const DAEMON_STATE_DIR_ENV: &str = "SHEPRD_DAEMON_STATE_DIR";

/// How long connecting waits for a free pipe instance on Windows.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(2);

pub(crate) fn run() -> Result<()> {
    let version = negotiated_version(|name| std::env::var(name).ok());
    if version >= MULTIPLEX_V3 {
        let paths = match std::env::var_os(DAEMON_STATE_DIR_ENV).filter(|v| !v.is_empty()) {
            Some(dir) => DaemonPaths::from_root(dir),
            None => DaemonPaths::discover().map_err(crate::daemon::Error::Core)?,
        };
        crate::daemon::ensure_running(&paths)?;
        let daemon_socket = Some(
            paths
                .daemon_socket_path()
                .map_err(crate::daemon::Error::Core)?,
        );
        return v3::serve(
            io::stdin(),
            io::stdout(),
            daemon_socket,
            sheprd_chat_protocol::endpoint_address,
            move |terminal_id| paths.pty_socket_path(terminal_id).ok(),
        );
    }
    let mux = if version >= sheprd_chat_protocol::mux::VERSION {
        Mux::host(MAX_STREAMS)
    } else {
        Mux::host_v1(MAX_STREAMS)
    };
    serve_with(
        mux,
        io::stdin(),
        io::stdout(),
        sheprd_chat_protocol::endpoint_address,
    )
}

fn negotiated_version(var: impl Fn(&str) -> Option<String>) -> u32 {
    var(CHAT_MUX_VERSION_ENV)
        .or_else(|| var(sheprd_chat_protocol::mux::VERSION_ENV))
        .and_then(|value| value.parse::<u32>().ok())
        .unwrap_or(sheprd_chat_protocol::mux::VERSION_V1)
}

/// Greets on `output`, then connects each stream opened on `input` to the
/// chat `address` finds for it, until the client goes away.
#[cfg(all(test, unix))]
fn serve(
    input: impl Read + Send + 'static,
    output: impl Write + Send + 'static,
    address: impl Fn(&EndpointId) -> Option<PathBuf>,
) -> Result<()> {
    serve_with(Mux::host(MAX_STREAMS), input, output, address)
}

fn serve_with(
    mux: Mux,
    input: impl Read + Send + 'static,
    output: impl Write + Send + 'static,
    address: impl Fn(&EndpointId) -> Option<PathBuf>,
) -> Result<()> {
    let sender = mux.clone();
    thread::Builder::new()
        .name("sheprd-acp-mux-out".into())
        .spawn(move || {
            let _ = sender.send_loop(output);
            sender.shutdown();
        })?;
    let receiver = mux.clone();
    thread::Builder::new()
        .name("sheprd-acp-mux-in".into())
        .spawn(move || receiver.receive_loop(input))?;
    // Returning ends the process, and with it every stream's threads and
    // sockets: the chats themselves only lose a client.
    while let Some((endpoint, stream)) = mux.accept() {
        let address = address(&endpoint);
        let closing = stream.clone();
        let spawned = thread::Builder::new()
            .name("sheprd-acp-mux-stream".into())
            .spawn(move || carry(address, stream));
        if spawned.is_err() {
            closing.close_with(CloseReason::Unreachable);
        }
    }
    Ok(())
}

/// Connects `stream` to the chat at `address` and copies both ways until
/// either side ends.
fn carry(address: Option<PathBuf>, stream: Stream) {
    let parts = address
        .ok_or_else(|| io::Error::from(io::ErrorKind::NotFound))
        .and_then(|address| Connection::connect(&address, CONNECT_TIMEOUT))
        .and_then(Connection::split)
        .and_then(|(reader, writer, closer)| Ok((reader, writer, closer.try_clone()?, closer)));
    let Ok((reader, writer, upstream_closer, closer)) = parts else {
        stream.close_with(CloseReason::Unreachable);
        return;
    };
    let upstream = stream.clone();
    let spawned = thread::Builder::new()
        .name("sheprd-acp-mux-up".into())
        .spawn(move || {
            let _ = crate::relay::pump(upstream, writer);
            upstream_closer.close();
        });
    if spawned.is_ok() {
        let _ = crate::relay::pump(reader, stream.clone());
    }
    stream.close();
    closer.close();
}

#[cfg(all(test, unix))]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests;
