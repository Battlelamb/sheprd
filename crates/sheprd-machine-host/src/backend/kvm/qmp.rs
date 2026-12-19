//! Bounded JSON QMP (QEMU Machine Protocol) client over a private Unix socket.
//!
//! Connects to `qmp.sock`, performs `qmp_capabilities` negotiation, issues
//! synchronous control commands (`system_powerdown`, `quit`, `stop`, `cont`),
//! and watches asynchronous QEMU events (`SHUTDOWN`, `STOP`) on a background
//! thread without blocking the UI thread.

use crate::{Error, Result};
use serde_json::{Value, json};
use std::{
    io::{BufRead as _, BufReader, Read as _, Write as _},
    os::unix::net::UnixStream,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        mpsc::{self, Receiver, Sender},
    },
    thread,
    time::{Duration, Instant},
};

/// Maximum bytes accepted on a single QMP JSON line.
const MAX_LINE_BYTES: usize = 256 * 1024;
/// Maximum time waiting for QEMU to create and accept on `qmp.sock`.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
const CONNECT_POLL: Duration = Duration::from_millis(25);
const COMMAND_TIMEOUT: Duration = Duration::from_secs(10);

struct PendingCommand {
    payload: Vec<u8>,
    reply: Sender<Result<Value>>,
}

/// Live QMP client handle backed by one dedicated reader/writer thread.
#[derive(Clone)]
pub struct QmpClient {
    tx: Sender<PendingCommand>,
    closed: Arc<Mutex<bool>>,
}

impl QmpClient {
    /// Connects to `qmp_sock` (polling until QEMU binds it), negotiates
    /// `qmp_capabilities`, and spawns the QMP event/command worker thread.
    pub fn connect(
        qmp_sock: PathBuf,
        on_shutdown: impl FnOnce(Option<String>) + Send + 'static,
    ) -> Result<Self> {
        let stream = connect_with_retry(&qmp_sock, CONNECT_TIMEOUT)?;
        stream
            .set_read_timeout(Some(Duration::from_millis(200)))
            .map_err(|source| Error::Framework(format!("qmp socket timeout: {source}")))?;
        stream
            .set_write_timeout(Some(COMMAND_TIMEOUT))
            .map_err(|source| Error::Framework(format!("qmp socket timeout: {source}")))?;

        let mut writer = stream
            .try_clone()
            .map_err(|source| Error::Framework(format!("qmp clone failed: {source}")))?;
        let mut reader = BufReader::new(stream);

        // Read QMP greeting.
        let greeting = read_bounded_json(&mut reader, Duration::from_secs(5))?;
        if greeting.get("QMP").is_none() {
            return Err(Error::Framework(
                "unexpected greeting on QMP control socket".to_owned(),
            ));
        }
        // Negotiate capabilities.
        let caps = serde_json::to_vec(&json!({ "execute": "qmp_capabilities" }))
            .map_err(|source| Error::Framework(format!("qmp serialize: {source}")))?;
        write_line(&mut writer, &caps)?;
        let ack = read_command_reply(&mut reader, Duration::from_secs(5))?;
        if ack.get("error").is_some() {
            return Err(Error::Framework(format!("qmp_capabilities refused: {ack}")));
        }

        let (tx, rx): (Sender<PendingCommand>, Receiver<PendingCommand>) = mpsc::channel();
        let closed = Arc::new(Mutex::new(false));
        let closed_worker = closed.clone();

        thread::Builder::new()
            .name("sheprd-qmp".to_owned())
            .spawn(move || {
                run_worker(reader, writer, rx, closed_worker, on_shutdown);
            })
            .map_err(|source| Error::Framework(format!("cannot spawn QMP thread: {source}")))?;

        Ok(Self { tx, closed })
    }

    /// Sends an ACPI power button press (`system_powerdown`).
    pub fn system_powerdown(&self) -> Result<()> {
        self.execute("system_powerdown", None).map(|_| ())
    }

    /// Requests immediate QEMU termination (`quit`).
    pub fn quit(&self) -> Result<()> {
        self.execute("quit", None).map(|_| ())
    }

    /// Queries QEMU's slirp usernet table for the kernel-assigned localhost
    /// host port forwarding to `guest_port` (configured via `hostfwd=tcp:127.0.0.1:0-:{guest_port}`).
    pub fn query_hostfwd_port(&self, guest_port: u16) -> Result<u16> {
        let reply = self.execute(
            "human-monitor-command",
            Some(json!({ "command-line": "info usernet" })),
        )?;
        let output = reply
            .get("return")
            .and_then(Value::as_str)
            .ok_or_else(|| Error::Framework("unexpected QMP `info usernet` reply".to_owned()))?;
        parse_usernet_hostfwd_port(output, guest_port).ok_or_else(|| {
            Error::Framework(format!(
                "QEMU did not report a loopback hostfwd port for guest port {guest_port}"
            ))
        })
    }

    /// Executes a QMP command and waits for its JSON reply.
    pub fn execute(&self, command: &str, arguments: Option<Value>) -> Result<Value> {
        if self.is_closed() {
            return Err(Error::Framework("QMP connection is closed".to_owned()));
        }
        let body = match arguments {
            Some(args) => json!({ "execute": command, "arguments": args }),
            None => json!({ "execute": command }),
        };
        let payload = serde_json::to_vec(&body)
            .map_err(|source| Error::Framework(format!("qmp serialize: {source}")))?;
        let (reply_tx, reply_rx) = mpsc::channel();
        self.tx
            .send(PendingCommand {
                payload,
                reply: reply_tx,
            })
            .map_err(|_| Error::Framework("QMP worker stopped".to_owned()))?;
        reply_rx
            .recv_timeout(COMMAND_TIMEOUT)
            .map_err(|_| Error::Framework(format!("QMP command `{command}` timed out")))?
    }

    pub fn is_closed(&self) -> bool {
        self.closed.lock().map(|guard| *guard).unwrap_or(true)
    }
}

fn run_worker(
    mut reader: BufReader<UnixStream>,
    mut writer: UnixStream,
    rx: Receiver<PendingCommand>,
    closed: Arc<Mutex<bool>>,
    on_shutdown: impl FnOnce(Option<String>),
) {
    let mut on_shutdown = Some(on_shutdown);
    let mut failure: Option<String> = None;

    loop {
        // Dispatch any queued commands first.
        while let Ok(cmd) = rx.try_recv() {
            let outcome = write_line(&mut writer, &cmd.payload)
                .and_then(|()| read_command_reply(&mut reader, COMMAND_TIMEOUT));
            let _ = cmd.reply.send(outcome);
        }

        // Poll for unsolicited events or EOF.
        match try_read_line(&mut reader) {
            Ok(Some(value)) => {
                if value.get("event").and_then(Value::as_str) == Some("SHUTDOWN") {
                    if let Some(cb) = on_shutdown.take() {
                        cb(None);
                    }
                    break;
                }
            }
            Ok(None) => {
                // Read timeout; loop back to service queued commands.
            }
            Err(reason) => {
                failure = reason;
                break;
            }
        }
    }

    if let Ok(mut guard) = closed.lock() {
        *guard = true;
    }
    if let Some(cb) = on_shutdown.take() {
        cb(failure);
    }
}

fn connect_with_retry(path: &Path, timeout: Duration) -> Result<UnixStream> {
    let deadline = Instant::now() + timeout;
    loop {
        match UnixStream::connect(path) {
            Ok(stream) => return Ok(stream),
            Err(error) => {
                if Instant::now() >= deadline {
                    return Err(Error::Framework(format!(
                        "cannot connect to QMP socket {}: {error}",
                        path.display()
                    )));
                }
                thread::sleep(CONNECT_POLL);
            }
        }
    }
}

fn write_line(writer: &mut UnixStream, payload: &[u8]) -> Result<()> {
    writer
        .write_all(payload)
        .and_then(|()| writer.write_all(b"\n"))
        .and_then(|()| writer.flush())
        .map_err(|source| Error::Framework(format!("qmp write failed: {source}")))
}

fn read_command_reply(reader: &mut BufReader<UnixStream>, timeout: Duration) -> Result<Value> {
    let deadline = Instant::now() + timeout;
    loop {
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return Err(Error::Framework("QMP reply timed out".to_owned()));
        }
        let value = read_bounded_json(reader, remaining)?;
        // Skip asynchronous events while waiting for a command return/error.
        if value.get("event").is_some() {
            continue;
        }
        if let Some(err) = value.get("error") {
            let desc = err
                .get("desc")
                .and_then(Value::as_str)
                .unwrap_or("QMP error");
            return Err(Error::Framework(desc.to_owned()));
        }
        return Ok(value);
    }
}

fn read_bounded_json(reader: &mut BufReader<UnixStream>, timeout: Duration) -> Result<Value> {
    let deadline = Instant::now() + timeout;
    loop {
        match try_read_line(reader) {
            Ok(Some(value)) => return Ok(value),
            Ok(None) => {
                if Instant::now() >= deadline {
                    return Err(Error::Framework("QMP read timed out".to_owned()));
                }
            }
            Err(Some(reason)) => return Err(Error::Framework(reason)),
            Err(None) => return Err(Error::Framework("QMP socket closed".to_owned())),
        }
    }
}

/// Attempts one bounded line read.
/// - `Ok(Some(val))`: parsed one JSON message.
/// - `Ok(None)`: socket read timed out (no data yet).
/// - `Err(None)`: clean EOF.
/// - `Err(Some(msg))`: protocol or I/O error.
fn try_read_line(
    reader: &mut BufReader<UnixStream>,
) -> std::result::Result<Option<Value>, Option<String>> {
    let mut buf = Vec::new();
    let mut limited = reader.by_ref().take(MAX_LINE_BYTES as u64 + 1);
    match limited.read_until(b'\n', &mut buf) {
        Ok(0) => Err(None),
        Ok(n) if n > MAX_LINE_BYTES => Err(Some("QMP message exceeded byte limit".to_owned())),
        Ok(_) => serde_json::from_slice(&buf)
            .map(Some)
            .map_err(|error| Some(format!("malformed QMP JSON: {error}"))),
        Err(error)
            if matches!(
                error.kind(),
                std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
            ) =>
        {
            Ok(None)
        }
        Err(error) => Err(Some(format!("QMP read error: {error}"))),
    }
}

/// Parses QEMU's `info usernet` output for the `127.0.0.1` `TCP[HOST_FORWARD]`
/// host port targeting `guest_port`.
fn parse_usernet_hostfwd_port(output: &str, guest_port: u16) -> Option<u16> {
    for line in output.lines() {
        let mut fields = line.split_whitespace();
        let Some(proto) = fields.next() else {
            continue;
        };
        if proto != "TCP[HOST_FORWARD]" {
            continue;
        }
        // Columns: Protocol[State] FD Source_Address Source_Port Dest_Address Dest_Port ...
        let _fd = fields.next()?;
        let source_addr = fields.next()?;
        let source_port: u16 = fields.next()?.parse().ok()?;
        let _dest_addr = fields.next()?;
        let dest_port: u16 = fields.next()?.parse().ok()?;
        if source_addr == "127.0.0.1" && source_port != 0 && dest_port == guest_port {
            return Some(source_port);
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::net::UnixListener;

    #[test]
    fn negotiates_executes_command_and_observes_shutdown_event() {
        let dir = tempfile::tempdir().ok();
        let Some(dir) = dir else { return };
        let sock = dir.path().join("qmp.sock");
        let listener = UnixListener::bind(&sock).ok();
        let Some(listener) = listener else { return };

        let server = thread::spawn(move || {
            let Ok((mut stream, _)) = listener.accept() else {
                return;
            };
            let _ = stream.write_all(b"{\"QMP\":{\"version\":{\"qemu\":{\"major\":10}}}}\n");
            let mut reader =
                BufReader::new(stream.try_clone().ok().unwrap_or_else(|| unreachable!()));
            let mut line = String::new();
            let _ = reader.read_line(&mut line);
            assert!(line.contains("qmp_capabilities"));
            let _ = stream.write_all(b"{\"return\":{}}\n");

            line.clear();
            let _ = reader.read_line(&mut line);
            assert!(line.contains("system_powerdown"));
            let _ = stream.write_all(b"{\"return\":{}}\n");
            let _ = stream.write_all(b"{\"event\":\"SHUTDOWN\",\"data\":{\"guest\":true}}\n");
        });

        let (done_tx, done_rx) = mpsc::channel();
        let client = QmpClient::connect(sock, move |err| {
            let _ = done_tx.send(err);
        });
        assert!(client.is_ok());
        let Ok(client) = client else { return };
        assert!(client.system_powerdown().is_ok());
        let shutdown = done_rx.recv_timeout(Duration::from_secs(3));
        assert_eq!(shutdown.ok(), Some(None));
        let _ = server.join();
    }

    #[test]
    fn parses_loopback_hostfwd_port_from_info_usernet() {
        let sample = concat!(
            "Hub -1 (sheprd-net0):\r\n",
            "  Protocol[State]    FD  Source Address  Port   Dest. Address  Port RecvQ SendQ\r\n",
            "  TCP[HOST_FORWARD]  10       0.0.0.0   2222       10.0.2.15    22     0     0\r\n",
            "  TCP[HOST_FORWARD]  11       127.0.0.1 46789       10.0.2.15  7470     0     0\r\n",
        );
        assert_eq!(parse_usernet_hostfwd_port(sample, 7470), Some(46789));
        assert_eq!(parse_usernet_hostfwd_port(sample, 22), None);
        assert_eq!(parse_usernet_hostfwd_port(sample, 8080), None);
    }

    #[test]
    fn queries_hostfwd_port_over_qmp() {
        let dir = tempfile::tempdir().ok();
        let Some(dir) = dir else { return };
        let sock = dir.path().join("qmp.sock");
        let listener = UnixListener::bind(&sock).ok();
        let Some(listener) = listener else { return };

        let server = thread::spawn(move || {
            let Ok((mut stream, _)) = listener.accept() else {
                return;
            };
            let _ = stream.write_all(b"{\"QMP\":{\"version\":{\"qemu\":{\"major\":10}}}}\n");
            let mut reader =
                BufReader::new(stream.try_clone().ok().unwrap_or_else(|| unreachable!()));
            let mut line = String::new();
            let _ = reader.read_line(&mut line);
            let _ = stream.write_all(b"{\"return\":{}}\n");

            line.clear();
            let _ = reader.read_line(&mut line);
            assert!(line.contains("info usernet"));
            let reply = json!({
                "return": "Hub -1 (sheprd-net0):\r\n  Protocol[State] FD Source Address Port Dest. Address Port RecvQ SendQ\r\n  TCP[HOST_FORWARD] 11 127.0.0.1 51234 10.0.2.15 7470 0 0\r\n"
            });
            let _ = stream.write_all(format!("{reply}\n").as_bytes());
        });

        let client = QmpClient::connect(sock, |_| {});
        assert!(client.is_ok());
        let Ok(client) = client else { return };
        assert_eq!(client.query_hostfwd_port(7470).ok(), Some(51234));
        let _ = server.join();
    }
}
