//! Raw PTY passthrough attach (`sheprd-acp a <term>` / `Prefix + s`) over
//! `pty-holder` sockets or `multiplex` v3 terminal streams.
//!
//! Passes raw terminal bytes straight through to the outer terminal (preserving
//! truecolor, kitty graphics, OSC 52, and mouse reporting untouched) after
//! replaying sanitized scrollback, while intercepting the configurable prefix
//! chord state machine.

use std::{
    io::{self, BufReader, BufWriter, Read, Write},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::Duration,
};

use anyhow::{Context, Result, anyhow};
use crossbeam_channel::{TryRecvError, bounded};
use sheprd_daemon::{
    holder_protocol::{
        DaemonToHolder, HolderToDaemon, read_from_holder, read_hello, write_to_holder,
    },
    protocol::{Op, TerminalId},
};

use super::{
    AttachOutcome,
    prefix::{PrefixAction, PrefixKey, PrefixOutput, PrefixStateMachine},
    scrollback_view,
    transport::{HostClient, StreamPair},
};

const INITIAL_SCROLLBACK_BYTES: usize = 512 * 1024;
const STDIN_POLL_TIMEOUT: Duration = Duration::from_millis(50);
const STDIN_BUF_SIZE: usize = 8192;

enum ReaderStatus {
    Exited {
        code: Option<i32>,
        signal: Option<i32>,
    },
    Disconnected,
}

/// RAII guard restoring cooked terminal mode whenever raw PTY attach leaves.
struct RawModeGuard {
    active: bool,
}

impl RawModeGuard {
    fn enter() -> Result<Self> {
        crossterm::terminal::enable_raw_mode().context("failed to enable terminal raw mode")?;
        Ok(Self { active: true })
    }

    fn pause(&mut self) {
        if self.active {
            let _ = crossterm::terminal::disable_raw_mode();
            self.active = false;
        }
    }

    fn resume(&mut self) -> Result<()> {
        if !self.active {
            crossterm::terminal::enable_raw_mode()
                .context("failed to re-enable terminal raw mode")?;
            self.active = true;
        }
        Ok(())
    }
}

impl Drop for RawModeGuard {
    fn drop(&mut self) {
        self.pause();
    }
}

/// Attaches the outer terminal directly to `terminal_id`'s live PTY holder.
pub(crate) fn run(
    host: &mut HostClient,
    terminal_id: &TerminalId,
    prefix: PrefixKey,
) -> Result<AttachOutcome> {
    let pair = host.open_pty_stream(terminal_id)?;
    let StreamPair {
        reader,
        writer,
        closer,
    } = pair;
    let mut reader = BufReader::new(reader);
    let mut writer = BufWriter::new(writer);

    let _hello = read_hello(&mut reader)
        .context("failed to read HolderHello")?
        .ok_or_else(|| anyhow!("PTY holder closed before sending HolderHello"))?;

    // Replay sanitized scrollback before entering live passthrough.
    write_to_holder(
        &mut writer,
        &DaemonToHolder::ReadScrollback {
            max_bytes: INITIAL_SCROLLBACK_BYTES,
        },
    )
    .context("failed to request PTY scrollback")?;

    let mut scrollback_bytes = Vec::new();
    let mut early_live_output = Vec::new();
    loop {
        match read_from_holder(&mut reader)? {
            Some(HolderToDaemon::ScrollbackChunk { bytes, eof, .. }) => {
                scrollback_bytes.extend_from_slice(&bytes);
                if eof {
                    break;
                }
            }
            Some(HolderToDaemon::Output { bytes, .. }) => {
                early_live_output.extend_from_slice(&bytes);
            }
            Some(HolderToDaemon::Meta(_)) => {}
            Some(HolderToDaemon::Exited { code, signal }) => {
                write_raw_stdout(&scrollback_bytes)?;
                write_raw_stdout(&early_live_output)?;
                return Ok(AttachOutcome::SessionEnded(format_exit_notice(
                    code, signal,
                )));
            }
            None => {
                write_raw_stdout(&scrollback_bytes)?;
                write_raw_stdout(&early_live_output)?;
                return Ok(AttachOutcome::SessionEnded(
                    "PTY holder disconnected".to_owned(),
                ));
            }
        }
    }

    // Clear screen cleanly before replaying scrollback and live output.
    {
        let mut out = io::stdout().lock();
        let _ = out.write_all(b"\x1b[2J\x1b[H");
        if !scrollback_bytes.is_empty() {
            let _ = out.write_all(&scrollback_bytes);
        }
        if !early_live_output.is_empty() {
            let _ = out.write_all(&early_live_output);
        }
        let _ = out.flush();
    }

    let mut last_size = send_current_size(&mut writer, host, terminal_id);

    let output_paused = Arc::new(AtomicBool::new(false));
    let reader_stop = Arc::new(AtomicBool::new(false));
    let (status_tx, status_rx) = bounded::<ReaderStatus>(2);

    let paused_flag = Arc::clone(&output_paused);
    let stop_flag = Arc::clone(&reader_stop);
    thread::Builder::new()
        .name(format!("attach-pty-{}", terminal_id.as_str()))
        .spawn(move || {
            holder_output_loop(reader, paused_flag, stop_flag, status_tx);
        })
        .context("failed to spawn PTY output reader thread")?;

    let mut raw_guard = RawModeGuard::enter()?;
    let mut prefix_sm = PrefixStateMachine::new(prefix);
    let mut stdin_buf = [0u8; STDIN_BUF_SIZE];

    let outcome = loop {
        match status_rx.try_recv() {
            Ok(ReaderStatus::Exited { code, signal }) => {
                break AttachOutcome::SessionEnded(format_exit_notice(code, signal));
            }
            Ok(ReaderStatus::Disconnected) | Err(TryRecvError::Disconnected) => {
                break AttachOutcome::SessionEnded("PTY holder disconnected".to_owned());
            }
            Err(TryRecvError::Empty) => {}
        }

        // Propagate outer terminal resizes cleanly.
        if let Ok(current_size) = crossterm::terminal::size()
            && current_size != last_size
            && current_size.0 > 0
            && current_size.1 > 0
        {
            last_size = current_size;
            let _ = write_to_holder(
                &mut writer,
                &DaemonToHolder::Resize {
                    cols: current_size.0,
                    rows: current_size.1,
                    pixel_w: 0,
                    pixel_h: 0,
                },
            );
            let _ = host.call(Op::ResizeTerminal {
                id: terminal_id.clone(),
                cols: current_size.0,
                rows: current_size.1,
            });
        }

        match poll_read_stdin(&mut stdin_buf, STDIN_POLL_TIMEOUT)? {
            StdinRead::Timeout => continue,
            StdinRead::Eof => break AttachOutcome::Detached,
            StdinRead::Bytes(n) => {
                let mut exit_outcome = None;
                for output in prefix_sm.feed_bytes(&stdin_buf[..n]) {
                    match output {
                        PrefixOutput::Forward(bytes) => {
                            if write_to_holder(&mut writer, &DaemonToHolder::Input { bytes })
                                .is_err()
                            {
                                exit_outcome = Some(AttachOutcome::SessionEnded(
                                    "PTY holder disconnected".to_owned(),
                                ));
                                break;
                            }
                        }
                        PrefixOutput::Action(action) => match action {
                            PrefixAction::Detach => {
                                exit_outcome = Some(AttachOutcome::Detached);
                                break;
                            }
                            PrefixAction::OpenSwitcher => {
                                exit_outcome = Some(AttachOutcome::OpenSwitcher);
                                break;
                            }
                            PrefixAction::NewSession => {
                                exit_outcome = Some(AttachOutcome::NewSession);
                                break;
                            }
                            PrefixAction::NextSession => {
                                exit_outcome = Some(AttachOutcome::NextSession);
                                break;
                            }
                            PrefixAction::PrevSession => {
                                exit_outcome = Some(AttachOutcome::PrevSession);
                                break;
                            }
                            PrefixAction::ClaimSize => {
                                last_size = send_current_size(&mut writer, host, terminal_id);
                            }
                            PrefixAction::ScrollbackMode => {
                                output_paused.store(true, Ordering::Release);
                                raw_guard.pause();
                                let _ = scrollback_view::run(host, terminal_id);
                                raw_guard.resume()?;
                                output_paused.store(false, Ordering::Release);
                                // Re-send size so fullscreen programs repaint cleanly.
                                last_size = send_current_size(&mut writer, host, terminal_id);
                            }
                        },
                    }
                }
                if let Some(done) = exit_outcome {
                    break done;
                }
            }
        }
    };

    reader_stop.store(true, Ordering::Release);
    // Inform holder to cleanly detach ONLY this client, keeping the shell alive!
    let _ = write_to_holder(
        &mut writer,
        &DaemonToHolder::Shutdown {
            preserve_shell: true,
        },
    );
    (closer)();
    drop(raw_guard);
    Ok(outcome)
}

fn holder_output_loop(
    mut reader: BufReader<Box<dyn Read + Send>>,
    paused: Arc<AtomicBool>,
    stop: Arc<AtomicBool>,
    status_tx: crossbeam_channel::Sender<ReaderStatus>,
) {
    while !stop.load(Ordering::Acquire) {
        match read_from_holder(&mut reader) {
            Ok(Some(HolderToDaemon::Output { bytes, .. })) => {
                if !paused.load(Ordering::Acquire) && !bytes.is_empty() {
                    let _ = write_raw_stdout(&bytes);
                }
            }
            Ok(Some(HolderToDaemon::Exited { code, signal })) => {
                let _ = status_tx.try_send(ReaderStatus::Exited { code, signal });
                return;
            }
            Ok(Some(HolderToDaemon::Meta(_) | HolderToDaemon::ScrollbackChunk { .. })) => {}
            Ok(None) | Err(_) => {
                let _ = status_tx.try_send(ReaderStatus::Disconnected);
                return;
            }
        }
    }
}

fn send_current_size(
    writer: &mut BufWriter<Box<dyn Write + Send>>,
    host: &mut HostClient,
    terminal_id: &TerminalId,
) -> (u16, u16) {
    let (cols, rows) = crossterm::terminal::size().unwrap_or((120, 40));
    let cols = cols.max(1);
    let rows = rows.max(1);
    let _ = write_to_holder(
        writer,
        &DaemonToHolder::Resize {
            cols,
            rows,
            pixel_w: 0,
            pixel_h: 0,
        },
    );
    let _ = host.call(Op::ResizeTerminal {
        id: terminal_id.clone(),
        cols,
        rows,
    });
    (cols, rows)
}

fn write_raw_stdout(bytes: &[u8]) -> io::Result<()> {
    if bytes.is_empty() {
        return Ok(());
    }
    let mut out = io::stdout().lock();
    out.write_all(bytes)?;
    out.flush()
}

fn format_exit_notice(code: Option<i32>, signal: Option<i32>) -> String {
    match (code, signal) {
        (Some(code), _) => format!("shell exited with status {code}"),
        (None, Some(sig)) => format!("shell terminated by signal {sig}"),
        (None, None) => "shell exited".to_owned(),
    }
}

enum StdinRead {
    Bytes(usize),
    Timeout,
    #[cfg_attr(not(unix), allow(dead_code))]
    Eof,
}

#[cfg(unix)]
fn poll_read_stdin(buf: &mut [u8], timeout: Duration) -> io::Result<StdinRead> {
    use rustix::event::{PollFd, PollFlags, Timespec, poll};

    let stdin = io::stdin();
    let ts = Timespec::try_from(timeout).unwrap_or(Timespec {
        tv_sec: 0,
        tv_nsec: 50_000_000,
    });
    let mut fds = [PollFd::new(&stdin, PollFlags::IN)];
    match poll(&mut fds, Some(&ts)) {
        Ok(0) => return Ok(StdinRead::Timeout),
        Ok(_) => {}
        Err(rustix::io::Errno::INTR) => return Ok(StdinRead::Timeout),
        Err(err) => return Err(io::Error::from(err)),
    }
    let revents = fds[0].revents();
    if revents.contains(PollFlags::IN) {
        let mut locked = stdin.lock();
        match locked.read(buf) {
            Ok(0) => Ok(StdinRead::Eof),
            Ok(n) => Ok(StdinRead::Bytes(n)),
            Err(err) if err.kind() == io::ErrorKind::Interrupted => Ok(StdinRead::Timeout),
            Err(err) => Err(err),
        }
    } else if revents.contains(PollFlags::HUP) || revents.contains(PollFlags::ERR) {
        Ok(StdinRead::Eof)
    } else {
        Ok(StdinRead::Timeout)
    }
}

#[cfg(not(unix))]
fn poll_read_stdin(buf: &mut [u8], timeout: Duration) -> io::Result<StdinRead> {
    use crossterm::event::Event;
    if !crossterm::event::poll(timeout)? {
        return Ok(StdinRead::Timeout);
    }
    match crossterm::event::read()? {
        Event::Key(key) => {
            let encoded = encode_fallback_key(key.code, key.modifiers);
            if encoded.is_empty() {
                return Ok(StdinRead::Timeout);
            }
            let n = encoded.len().min(buf.len());
            buf[..n].copy_from_slice(&encoded[..n]);
            Ok(StdinRead::Bytes(n))
        }
        Event::Paste(text) => {
            let bytes = text.as_bytes();
            let n = bytes.len().min(buf.len());
            buf[..n].copy_from_slice(&bytes[..n]);
            Ok(StdinRead::Bytes(n))
        }
        _ => Ok(StdinRead::Timeout),
    }
}

#[cfg(not(unix))]
fn encode_fallback_key(
    code: crossterm::event::KeyCode,
    modifiers: crossterm::event::KeyModifiers,
) -> Vec<u8> {
    use crossterm::event::{KeyCode, KeyModifiers};
    match code {
        KeyCode::Char(' ' | '@') if modifiers.contains(KeyModifiers::CONTROL) => vec![0x00],
        KeyCode::Char(c)
            if modifiers.contains(KeyModifiers::CONTROL) && c.is_ascii_alphabetic() =>
        {
            vec![(c.to_ascii_lowercase() as u8) - b'a' + 1]
        }
        KeyCode::Char(c) => {
            let mut out = [0u8; 4];
            c.encode_utf8(&mut out).as_bytes().to_vec()
        }
        KeyCode::Enter => vec![b'\r'],
        KeyCode::Backspace => vec![0x7f],
        KeyCode::Tab => vec![b'\t'],
        KeyCode::Esc => vec![0x1b],
        _ => Vec::new(),
    }
}
