//! Raw PTY passthrough attach (`sheprd-acp a <term>` / `Prefix + s`) over
//! `pty-holder` sockets or `multiplex` v3 terminal streams.
//!
//! Passes raw terminal bytes straight through to the outer terminal (preserving
//! truecolor, kitty graphics, and mouse reporting untouched) after replaying
//! sanitized scrollback, while intercepting the configurable prefix chord state
//! machine. Untrusted OSC 52 clipboard writes from session output are stripped
//! by default unless `SHEPRD_ALLOW_OSC52=1` is set.

use std::{
    io::{self, BufReader, BufWriter, Read, Write},
    sync::{
        Arc, Mutex, PoisonError,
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
    protocol::{Op, ReplyBody, TerminalId},
};

use super::{
    AttachOutcome,
    prefix::{PrefixAction, PrefixKey, PrefixOutput, PrefixStateMachine},
    scrollback_view,
    transport::HostClient,
};

const INITIAL_SCROLLBACK_BYTES: usize = 512 * 1024;
const COPY_MODE_BUFFER_LIMIT: usize = 2 * 1024 * 1024;
const MAX_OSC52_DROP_BYTES: usize = 4 * 1024 * 1024;
const STDIN_POLL_TIMEOUT: Duration = Duration::from_millis(50);
const STDIN_BUF_SIZE: usize = 8192;

/// Environment variable that opts into passing session OSC 52 clipboard writes
/// straight through to the outer terminal (`SHEPRD_ALLOW_OSC52=1`).
pub(crate) const ALLOW_OSC52_ENV: &str = "SHEPRD_ALLOW_OSC52";

enum ReaderStatus {
    Exited {
        code: Option<i32>,
        signal: Option<i32>,
    },
    Disconnected,
}

/// Buffers live PTY output arriving while the user is viewing local copy mode
/// (`Prefix + [`) so commands finishing during copy mode are never hidden.
#[derive(Default)]
struct PauseBuffer {
    paused: bool,
    buffered: Vec<u8>,
    overflowed: bool,
}

impl PauseBuffer {
    fn pause(&mut self) {
        self.paused = true;
        self.buffered.clear();
        self.overflowed = false;
    }

    fn push_if_paused(&mut self, bytes: &[u8]) -> bool {
        if !self.paused {
            return false;
        }
        let room = COPY_MODE_BUFFER_LIMIT.saturating_sub(self.buffered.len());
        if bytes.len() <= room {
            self.buffered.extend_from_slice(bytes);
        } else {
            self.buffered.extend_from_slice(&bytes[..room]);
            self.overflowed = true;
        }
        true
    }

    fn resume_take(&mut self) -> (Vec<u8>, bool) {
        self.paused = false;
        let overflowed = self.overflowed;
        self.overflowed = false;
        (std::mem::take(&mut self.buffered), overflowed)
    }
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
    let (reader, writer, mut close_guard) = pair.into_parts();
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
    let mut scrollback_end_seq = 0u64;
    let mut early_live_output: Vec<(u64, Vec<u8>)> = Vec::new();
    let mut osc52_filter = Osc52Filter::from_env();

    loop {
        match read_from_holder(&mut reader)? {
            Some(HolderToDaemon::ScrollbackChunk { offset, bytes, eof }) => {
                let chunk_end = offset.saturating_add(bytes.len() as u64);
                scrollback_end_seq = scrollback_end_seq.max(chunk_end);
                scrollback_bytes.extend_from_slice(&bytes);
                if eof {
                    break;
                }
            }
            Some(HolderToDaemon::Output { seq, bytes }) => {
                early_live_output.push((seq, bytes));
            }
            Some(HolderToDaemon::Meta(_)) => {}
            Some(HolderToDaemon::Exited { code, signal }) => {
                let deduped = dedup_early_live_output(scrollback_end_seq, &early_live_output);
                write_filtered_stdout(&mut osc52_filter, &scrollback_bytes)?;
                write_filtered_stdout(&mut osc52_filter, &deduped)?;
                return Ok(AttachOutcome::SessionEnded(format_exit_notice(
                    code, signal,
                )));
            }
            None => {
                let deduped = dedup_early_live_output(scrollback_end_seq, &early_live_output);
                write_filtered_stdout(&mut osc52_filter, &scrollback_bytes)?;
                write_filtered_stdout(&mut osc52_filter, &deduped)?;
                return Ok(AttachOutcome::SessionEnded(
                    "PTY holder disconnected".to_owned(),
                ));
            }
        }
    }

    let tail_live = dedup_early_live_output(scrollback_end_seq, &early_live_output);

    // Clear screen cleanly before replaying sanitized scrollback and non-overlapping live tail.
    {
        let filtered_scrollback = osc52_filter.filter(&scrollback_bytes);
        let filtered_tail = osc52_filter.filter(&tail_live);
        let mut out = io::stdout().lock();
        let _ = out.write_all(b"\x1b[2J\x1b[H");
        if !filtered_scrollback.is_empty() {
            let _ = out.write_all(&filtered_scrollback);
        }
        if !filtered_tail.is_empty() {
            let _ = out.write_all(&filtered_tail);
        }
        let _ = out.flush();
    }

    let mut last_size = send_current_size(&mut writer, host, terminal_id);

    let pause_buffer = Arc::new(Mutex::new(PauseBuffer::default()));
    let reader_stop = Arc::new(AtomicBool::new(false));
    let (status_tx, status_rx) = bounded::<ReaderStatus>(2);

    let paused_ref = Arc::clone(&pause_buffer);
    let stop_flag = Arc::clone(&reader_stop);
    thread::Builder::new()
        .name(format!("attach-pty-{}", terminal_id.as_str()))
        .spawn(move || {
            holder_output_loop(reader, paused_ref, stop_flag, osc52_filter, status_tx);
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
                                pause_buffer
                                    .lock()
                                    .unwrap_or_else(PoisonError::into_inner)
                                    .pause();
                                raw_guard.pause();
                                let _ = scrollback_view::run(host, terminal_id);
                                raw_guard.resume()?;
                                let (buffered, overflowed) = pause_buffer
                                    .lock()
                                    .unwrap_or_else(PoisonError::into_inner)
                                    .resume_take();
                                if overflowed {
                                    replay_capture_refresh(host, terminal_id);
                                } else if !buffered.is_empty() {
                                    let _ = write_raw_stdout(&buffered);
                                }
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
    close_guard.close_now();
    drop(raw_guard);
    Ok(outcome)
}

fn holder_output_loop(
    mut reader: BufReader<Box<dyn Read + Send>>,
    pause_buffer: Arc<Mutex<PauseBuffer>>,
    stop: Arc<AtomicBool>,
    mut osc52_filter: Osc52Filter,
    status_tx: crossbeam_channel::Sender<ReaderStatus>,
) {
    while !stop.load(Ordering::Acquire) {
        match read_from_holder(&mut reader) {
            Ok(Some(HolderToDaemon::Output { bytes, .. })) => {
                if bytes.is_empty() {
                    continue;
                }
                let filtered = osc52_filter.filter(&bytes);
                if filtered.is_empty() {
                    continue;
                }
                let mut guard = pause_buffer.lock().unwrap_or_else(PoisonError::into_inner);
                if !guard.push_if_paused(&filtered) {
                    drop(guard);
                    let _ = write_raw_stdout(&filtered);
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

fn replay_capture_refresh(host: &mut HostClient, terminal_id: &TerminalId) {
    if let Ok(ReplyBody::Capture { bytes }) = host.call(Op::CaptureTerminal {
        id: terminal_id.clone(),
        max_bytes: Some(INITIAL_SCROLLBACK_BYTES),
    }) {
        let mut filter = Osc52Filter::from_env();
        let filtered = filter.filter(&bytes);
        let mut out = io::stdout().lock();
        let _ = out.write_all(b"\x1b[2J\x1b[H");
        if !filtered.is_empty() {
            let _ = out.write_all(&filtered);
        }
        let _ = out.flush();
    }
}

/// Drops any live `Output { seq, bytes }` frames already covered by the
/// replayed `ScrollbackChunk` range ending at `scrollback_end_seq`.
pub(crate) fn dedup_early_live_output(
    scrollback_end_seq: u64,
    early: &[(u64, Vec<u8>)],
) -> Vec<u8> {
    let mut out = Vec::new();
    for (end_seq, bytes) in early {
        if *end_seq <= scrollback_end_seq || bytes.is_empty() {
            continue;
        }
        let start_seq = end_seq.saturating_sub(bytes.len() as u64);
        let skip = usize::try_from(scrollback_end_seq.saturating_sub(start_seq))
            .unwrap_or(bytes.len())
            .min(bytes.len());
        out.extend_from_slice(&bytes[skip..]);
    }
    out
}

/// Streaming, bounded filter stripping untrusted OSC 52 clipboard escape
/// sequences (`ESC ] 52 ; ... BEL/ST` or C1 `0x9d 52 ; ...`) while leaving
/// truecolor, kitty graphics, mouse, and all other escapes untouched.
#[derive(Debug)]
pub(crate) struct Osc52Filter {
    allow: bool,
    state: Osc52State,
}

#[derive(Debug)]
enum Osc52State {
    Ground,
    Esc,
    OscPrefix(Vec<u8>),
    DropOsc52 { esc_seen: bool, dropped: usize },
}

impl Osc52Filter {
    pub(crate) fn from_env() -> Self {
        let allow = std::env::var(ALLOW_OSC52_ENV)
            .ok()
            .is_some_and(|v| matches!(v.trim(), "1" | "true" | "TRUE" | "yes" | "YES"));
        Self::new(allow)
    }

    pub(crate) const fn new(allow: bool) -> Self {
        Self {
            allow,
            state: Osc52State::Ground,
        }
    }

    pub(crate) fn filter(&mut self, input: &[u8]) -> Vec<u8> {
        if self.allow || input.is_empty() {
            return input.to_vec();
        }
        let mut out = Vec::with_capacity(input.len());
        for &byte in input {
            let state = std::mem::replace(&mut self.state, Osc52State::Ground);
            self.state = match state {
                Osc52State::Ground => match byte {
                    0x1b => Osc52State::Esc,
                    0x9d => Osc52State::OscPrefix(vec![0x9d]),
                    _ => {
                        out.push(byte);
                        Osc52State::Ground
                    }
                },
                Osc52State::Esc => match byte {
                    b']' => Osc52State::OscPrefix(vec![0x1b, b']']),
                    0x1b => {
                        out.push(0x1b);
                        Osc52State::Esc
                    }
                    _ => {
                        out.push(0x1b);
                        out.push(byte);
                        Osc52State::Ground
                    }
                },
                Osc52State::OscPrefix(mut buf) => {
                    let intro_len = if buf.first() == Some(&0x9d) { 1 } else { 2 };
                    let target = b"52;";
                    let matched_so_far = buf.len().saturating_sub(intro_len);
                    if matched_so_far < target.len() && byte == target[matched_so_far] {
                        buf.push(byte);
                        if matched_so_far + 1 == target.len() {
                            Osc52State::DropOsc52 {
                                esc_seen: false,
                                dropped: 0,
                            }
                        } else {
                            Osc52State::OscPrefix(buf)
                        }
                    } else {
                        out.extend_from_slice(&buf);
                        match byte {
                            0x1b => Osc52State::Esc,
                            0x9d => Osc52State::OscPrefix(vec![0x9d]),
                            _ => {
                                out.push(byte);
                                Osc52State::Ground
                            }
                        }
                    }
                }
                Osc52State::DropOsc52 { esc_seen, dropped } => {
                    if byte == 0x07
                        || byte == 0x9c
                        || (esc_seen && byte == b'\\')
                        || dropped >= MAX_OSC52_DROP_BYTES
                    {
                        Osc52State::Ground
                    } else {
                        Osc52State::DropOsc52 {
                            esc_seen: byte == 0x1b,
                            dropped: dropped.saturating_add(1),
                        }
                    }
                }
            };
        }
        out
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

fn write_filtered_stdout(filter: &mut Osc52Filter, bytes: &[u8]) -> io::Result<()> {
    if bytes.is_empty() {
        return Ok(());
    }
    let filtered = filter.filter(bytes);
    write_raw_stdout(&filtered)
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
