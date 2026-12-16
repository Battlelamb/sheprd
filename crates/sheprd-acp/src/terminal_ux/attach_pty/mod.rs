//! Raw PTY passthrough attach (`sheprd-acp a <term>` / `Prefix + s`) over
//! `pty-holder` sockets or `multiplex` v3 terminal streams.
//!
//! Passes raw terminal bytes straight through to the outer terminal (preserving
//! truecolor, kitty graphics, and mouse reporting untouched) after replaying
//! sanitized scrollback, while intercepting the configurable prefix chord state
//! machine. Untrusted OSC 52 clipboard writes from session output are stripped
//! by default unless `SHEPRD_ALLOW_OSC52=1` is set.

mod filter;
mod screen;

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
    protocol::{Op, TerminalId},
    scrollback::REPLAY_RESET_SUFFIX,
};

pub(crate) use self::{
    filter::Osc52Filter,
    screen::{ShadowScreen, TERMINAL_MODE_RESET},
};
use super::{
    AttachOutcome,
    prefix::{PrefixAction, PrefixKey, PrefixOutput, PrefixStateMachine},
    scrollback_view,
    transport::HostClient,
};

const INITIAL_SCROLLBACK_BYTES: usize = 512 * 1024;
const COPY_MODE_BUFFER_LIMIT: usize = 2 * 1024 * 1024;
const STDIN_POLL_TIMEOUT: Duration = Duration::from_millis(50);
const STDIN_BUF_SIZE: usize = 8192;
const RESIZE_BOUNCE_DELAY: Duration = Duration::from_millis(20);

enum ReaderStatus {
    Exited {
        code: Option<i32>,
        signal: Option<i32>,
    },
    Disconnected,
}

/// Buffers live PTY output arriving while the user is viewing local copy mode
/// (`Prefix + [`) and maintains a lightweight shadow viewport emulator so
/// returning to fullscreen apps (`vim`, `less`, `htop`) faithfully rebuilds
/// the alternate screen, cursor, and active terminal modes immediately.
struct PauseBuffer {
    paused: bool,
    buffered: Vec<u8>,
    overflowed: bool,
    screen: ShadowScreen,
}

impl PauseBuffer {
    fn new(cols: u16, rows: u16) -> Self {
        Self {
            paused: false,
            buffered: Vec::new(),
            overflowed: false,
            screen: ShadowScreen::new(cols, rows),
        }
    }

    fn observe_output(&mut self, bytes: &[u8]) {
        self.screen.feed(bytes);
    }

    fn resize(&mut self, cols: u16, rows: u16) {
        self.screen.resize(cols, rows);
    }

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

    fn is_alt_screen(&self) -> bool {
        self.screen.is_alt_screen()
    }

    /// Restores the attached terminal screen and active input modes while
    /// holding the pause lock so live output can never reorder ahead of it,
    /// then clears `paused`. Returns `true` when the active session is on the
    /// alternate screen so the caller can also trigger a `SIGWINCH` bounce.
    fn flush_and_resume(&mut self) -> io::Result<bool> {
        let was_alt = self.screen.is_alt_screen();
        let result = if was_alt || self.overflowed {
            // `self.screen` already absorbed every byte that arrived during
            // copy mode, so rebuilding from the shadow frame restores the
            // exact fullscreen screen, cursor, and modes immediately even for
            // idle apps that ignore SIGWINCH.
            let restore = self.screen.render_restore_sequence();
            write_raw_stdout(&restore)
        } else {
            let modes = self.screen.render_modes_only();
            if modes.is_empty() && self.buffered.is_empty() {
                Ok(())
            } else {
                let mut out = io::stdout().lock();
                if !modes.is_empty() {
                    out.write_all(&modes)?;
                }
                if !self.buffered.is_empty() {
                    out.write_all(&self.buffered)?;
                }
                out.flush()
            }
        };
        self.buffered.clear();
        self.overflowed = false;
        self.paused = false;
        result.map(|()| was_alt)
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
        match read_from_holder(&mut reader) {
            Ok(Some(HolderToDaemon::ScrollbackChunk { offset, bytes, eof })) => {
                let chunk_end = offset.saturating_add(bytes.len() as u64);
                scrollback_end_seq = scrollback_end_seq.max(chunk_end);
                scrollback_bytes.extend_from_slice(&bytes);
                if eof {
                    break;
                }
            }
            Ok(Some(HolderToDaemon::Output { seq, bytes })) => {
                early_live_output.push((seq, bytes));
            }
            Ok(Some(HolderToDaemon::Meta(_))) => {}
            Ok(Some(HolderToDaemon::Exited { code, signal })) => {
                let deduped = dedup_early_live_output(scrollback_end_seq, &early_live_output);
                write_filtered_stdout(&mut osc52_filter, &scrollback_bytes)?;
                write_filtered_stdout(&mut osc52_filter, &deduped)?;
                return Ok(AttachOutcome::SessionEnded(format_exit_notice(
                    code, signal,
                )));
            }
            Ok(None) | Err(_) => {
                let deduped = dedup_early_live_output(scrollback_end_seq, &early_live_output);
                write_filtered_stdout(&mut osc52_filter, &scrollback_bytes)?;
                write_filtered_stdout(&mut osc52_filter, &deduped)?;
                return Ok(AttachOutcome::Disconnected(
                    "PTY stream disconnected".to_owned(),
                ));
            }
        }
    }

    let tail_live = dedup_early_live_output(scrollback_end_seq, &early_live_output);
    let (init_cols, init_rows) = crossterm::terminal::size().unwrap_or((120, 40));
    let mut pause_state = PauseBuffer::new(init_cols.max(1), init_rows.max(1));

    let (init_replay, initial_alt_screen) = build_initial_attach_replay(
        &mut osc52_filter,
        &mut pause_state,
        &scrollback_bytes,
        &tail_live,
    );
    let _ = write_raw_stdout(&init_replay);

    let mut last_size = if initial_alt_screen {
        bounce_resize_for_repaint(&mut writer, host, terminal_id)
    } else {
        send_current_size(&mut writer, host, terminal_id)
    };
    pause_state.resize(last_size.0, last_size.1);

    let pause_buffer = Arc::new(Mutex::new(pause_state));
    let reader_stop = Arc::new(AtomicBool::new(false));
    let (status_tx, status_rx) = bounded::<ReaderStatus>(2);

    let paused_ref = Arc::clone(&pause_buffer);
    let stop_flag = Arc::clone(&reader_stop);
    let reader_thread = thread::Builder::new()
        .name(format!("attach-pty-{}", terminal_id.as_str()))
        .spawn(move || {
            holder_output_loop(reader, paused_ref, stop_flag, osc52_filter, status_tx);
        })
        .context("failed to spawn PTY output reader thread")?;

    let mut raw_guard = RawModeGuard::enter()?;
    let mut prefix_sm = PrefixStateMachine::new(prefix);
    let mut stdin_buf = [0u8; STDIN_BUF_SIZE];

    let outcome_result: Result<AttachOutcome> = 'attach: loop {
        match status_rx.try_recv() {
            Ok(ReaderStatus::Exited { code, signal }) => {
                break Ok(AttachOutcome::SessionEnded(format_exit_notice(
                    code, signal,
                )));
            }
            Ok(ReaderStatus::Disconnected) | Err(TryRecvError::Disconnected) => {
                break Ok(AttachOutcome::Disconnected(
                    "PTY stream disconnected".to_owned(),
                ));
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
            pause_buffer
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .resize(current_size.0, current_size.1);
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

        let stdin_read = match poll_read_stdin(&mut stdin_buf, STDIN_POLL_TIMEOUT) {
            Ok(read) => read,
            Err(err) => break Err(err.into()),
        };

        match stdin_read {
            StdinRead::Timeout => continue,
            StdinRead::Eof => break Ok(AttachOutcome::Detached),
            StdinRead::Bytes(n) => {
                let mut exit_outcome = None;
                for output in prefix_sm.feed_bytes(&stdin_buf[..n]) {
                    match output {
                        PrefixOutput::Forward(bytes) => {
                            if write_to_holder(&mut writer, &DaemonToHolder::Input { bytes })
                                .is_err()
                            {
                                exit_outcome = Some(AttachOutcome::Disconnected(
                                    "PTY stream disconnected".to_owned(),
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
                                pause_buffer
                                    .lock()
                                    .unwrap_or_else(PoisonError::into_inner)
                                    .resize(last_size.0, last_size.1);
                            }
                            PrefixAction::ScrollbackMode => {
                                pause_buffer
                                    .lock()
                                    .unwrap_or_else(PoisonError::into_inner)
                                    .pause();
                                raw_guard.pause();
                                let _ = scrollback_view::run(host, terminal_id);
                                if let Err(err) = raw_guard.resume() {
                                    pause_buffer
                                        .lock()
                                        .unwrap_or_else(PoisonError::into_inner)
                                        .paused = false;
                                    break 'attach Err(err);
                                }
                                let (cols, rows) = crossterm::terminal::size().unwrap_or(last_size);
                                let needs_sigwinch_bounce = {
                                    let mut guard =
                                        pause_buffer.lock().unwrap_or_else(PoisonError::into_inner);
                                    if cols > 0 && rows > 0 && (cols, rows) != last_size {
                                        guard.resize(cols, rows);
                                    }
                                    guard.flush_and_resume().unwrap_or(false)
                                };
                                // Shadow screen already rebuilt the fullscreen view
                                // immediately; also trigger a SIGWINCH bounce so
                                // fullscreen apps refresh if dimensions changed.
                                if needs_sigwinch_bounce {
                                    last_size =
                                        bounce_resize_for_repaint(&mut writer, host, terminal_id);
                                } else {
                                    last_size = send_current_size(&mut writer, host, terminal_id);
                                }
                            }
                        },
                    }
                }
                if let Some(done) = exit_outcome {
                    break Ok(done);
                }
            }
        }
    };

    // Stop the holder output reader BEFORE resetting terminal modes so no
    // late PTY bytes can re-enable alt-screen, mouse tracking, or paste mode.
    reader_stop.store(true, Ordering::Release);
    let _ = write_to_holder(
        &mut writer,
        &DaemonToHolder::Shutdown {
            preserve_shell: true,
        },
    );
    close_guard.close_now();
    let _ = reader_thread.join();
    let _ = write_raw_stdout(TERMINAL_MODE_RESET);
    drop(raw_guard);
    outcome_result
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
                // Hold `pause_buffer` across the stdout write so live output
                // is strictly serialized with copy-mode repaint and resume.
                let mut guard = pause_buffer.lock().unwrap_or_else(PoisonError::into_inner);
                guard.observe_output(&filtered);
                if !guard.push_if_paused(&filtered) {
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

/// Builds the initial attach replay payload while populating `pause_state`'s
/// shadow viewport. When an existing fullscreen alternate-screen app is active,
/// replays the sanitized scrollback without the trailing `REPLAY_RESET_SUFFIX`
/// (`?1049l`) plus non-overlapping live tail so saved kitty graphics, colors,
/// and terminal modes reach the outer terminal verbatim.
fn build_initial_attach_replay(
    osc52_filter: &mut Osc52Filter,
    pause_state: &mut PauseBuffer,
    scrollback_bytes: &[u8],
    tail_live: &[u8],
) -> (Vec<u8>, bool) {
    let filtered_scrollback = osc52_filter.filter(scrollback_bytes);
    let filtered_tail = osc52_filter.filter(tail_live);
    let scrollback_body = filtered_scrollback
        .strip_suffix(REPLAY_RESET_SUFFIX)
        .unwrap_or(&filtered_scrollback);
    pause_state.observe_output(scrollback_body);
    pause_state.observe_output(&filtered_tail);
    let was_alt = pause_state.is_alt_screen();

    let mut out = Vec::with_capacity(filtered_scrollback.len() + filtered_tail.len() + 64);
    out.extend_from_slice(b"\x1b[2J\x1b[H");
    if was_alt {
        out.extend_from_slice(scrollback_body);
        out.extend_from_slice(&filtered_tail);
    } else {
        let modes = pause_state.screen.render_modes_only();
        out.extend_from_slice(&filtered_scrollback);
        out.extend_from_slice(&filtered_tail);
        out.extend_from_slice(&modes);
    }
    (out, was_alt)
}

#[cfg(test)]
pub(crate) fn initial_attach_replay_for_test(
    scrollback_bytes: &[u8],
    tail_live: &[u8],
    cols: u16,
    rows: u16,
) -> (Vec<u8>, bool) {
    let mut filter = Osc52Filter::new(false);
    let mut pause = PauseBuffer::new(cols, rows);
    build_initial_attach_replay(&mut filter, &mut pause, scrollback_bytes, tail_live)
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

/// Forces a real `SIGWINCH` delivery by transiently resizing by 1 cell before
/// restoring the exact outer terminal dimensions, prompting fullscreen apps
/// (`vim`, `less`, `htop`) to repaint after returning from local copy mode.
fn bounce_resize_for_repaint(
    writer: &mut BufWriter<Box<dyn Write + Send>>,
    host: &mut HostClient,
    terminal_id: &TerminalId,
) -> (u16, u16) {
    let (cols, rows) = crossterm::terminal::size().unwrap_or((120, 40));
    let cols = cols.max(1);
    let rows = rows.max(1);
    let (temp_cols, temp_rows) = if cols > 1 {
        (cols - 1, rows)
    } else if rows > 1 {
        (cols, rows - 1)
    } else {
        (cols + 1, rows)
    };
    let _ = write_to_holder(
        writer,
        &DaemonToHolder::Resize {
            cols: temp_cols,
            rows: temp_rows,
            pixel_w: 0,
            pixel_h: 0,
        },
    );
    thread::sleep(RESIZE_BOUNCE_DELAY);
    send_current_size(writer, host, terminal_id)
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
