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
    scrollback::REPLAY_RESET_SUFFIX,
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

/// Escape sequence written on every attach exit path (after stopping the
/// holder output reader) to leave alternate screen, disable mouse/focus/paste
/// reporting, reset SGR attributes, and restore the visible cursor.
pub(crate) const TERMINAL_MODE_RESET: &[u8] =
    b"\x1b[?1000l\x1b[?1002l\x1b[?1003l\x1b[?1006l\x1b[?1015l\x1b[?1004l\x1b[?2004l\x1b[?1049l\x1b[0m\x1b[?25h";

enum ReaderStatus {
    Exited {
        code: Option<i32>,
        signal: Option<i32>,
    },
    Disconnected,
}

/// Tracks whether the attached PTY is currently using the alternate screen
/// buffer (`?1049h` / `?1047h` / `?47h` vs `l`) so returning from local copy
/// mode restores fullscreen apps (`vim`, `less`, `htop`) onto the alternate
/// screen and forces a repaint.
#[derive(Default)]
pub(crate) struct AltScreenTracker {
    active: bool,
    tail: Vec<u8>,
}

impl AltScreenTracker {
    pub(crate) fn feed(&mut self, bytes: &[u8]) {
        const ENTER_SEQS: [&[u8]; 3] = [b"\x1b[?1049h", b"\x1b[?1047h", b"\x1b[?47h"];
        const LEAVE_SEQS: [&[u8]; 3] = [b"\x1b[?1049l", b"\x1b[?1047l", b"\x1b[?47l"];
        const MAX_SEQ_LEN: usize = 8;

        let mut scan = Vec::with_capacity(self.tail.len() + bytes.len());
        scan.extend_from_slice(&self.tail);
        scan.extend_from_slice(bytes);

        let mut i = 0;
        while i < scan.len() {
            if scan[i] == 0x1b {
                let rem = &scan[i..];
                if let Some(seq) = ENTER_SEQS.iter().find(|s| rem.starts_with(s)) {
                    self.active = true;
                    i += seq.len();
                    continue;
                }
                if let Some(seq) = LEAVE_SEQS.iter().find(|s| rem.starts_with(s)) {
                    self.active = false;
                    i += seq.len();
                    continue;
                }
            }
            i += 1;
        }

        let keep = scan.len().min(MAX_SEQ_LEN - 1);
        self.tail.clear();
        self.tail.extend_from_slice(&scan[scan.len() - keep..]);
    }

    pub(crate) const fn is_active(&self) -> bool {
        self.active
    }
}

/// Buffers live PTY output arriving while the user is viewing local copy mode
/// (`Prefix + [`) so commands finishing during copy mode are never hidden.
#[derive(Default)]
struct PauseBuffer {
    paused: bool,
    buffered: Vec<u8>,
    overflowed: bool,
    alt_screen: AltScreenTracker,
}

impl PauseBuffer {
    fn observe_output(&mut self, bytes: &[u8]) {
        self.alt_screen.feed(bytes);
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

    fn is_overflowed(&self) -> bool {
        self.overflowed
    }

    fn is_alt_screen(&self) -> bool {
        self.alt_screen.is_active()
    }

    /// Replays buffered output (or a pre-fetched sanitized capture on overflow)
    /// while holding the pause lock so live writes can never reorder ahead of it,
    /// restores the alternate screen when a fullscreen app was active, then
    /// clears `paused`. Returns `true` when the caller should force a SIGWINCH
    /// resize bounce so fullscreen apps repaint immediately.
    fn flush_and_resume(&mut self, capture_override: Option<&[u8]>) -> io::Result<bool> {
        let was_alt = self.alt_screen.is_active();
        let result = if was_alt {
            // `ratatui::restore()` left the alternate screen; re-enter it so
            // fullscreen apps (`vim`, `less`, etc.) stay on the alternate buffer.
            let mut out = io::stdout().lock();
            out.write_all(b"\x1b[?1049h")?;
            if !self.buffered.is_empty() {
                out.write_all(&self.buffered)?;
            }
            out.flush()
        } else if let Some(capture) = capture_override {
            let mut out = io::stdout().lock();
            out.write_all(b"\x1b[2J\x1b[H")?;
            if !capture.is_empty() {
                out.write_all(capture)?;
            }
            out.flush()
        } else if !self.buffered.is_empty() {
            write_raw_stdout(&self.buffered)
        } else {
            Ok(())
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

    let mut pause_state = PauseBuffer::default();
    // Clear screen cleanly before replaying sanitized scrollback and non-overlapping live tail.
    let initial_alt_screen = {
        let filtered_scrollback = osc52_filter.filter(&scrollback_bytes);
        let filtered_tail = osc52_filter.filter(&tail_live);
        // `ReadScrollback` appends `REPLAY_RESET_SUFFIX` (which ends with `?1049l`)
        // to sanitize historical scrollback; strip that synthetic trailer before
        // tracking whether an already-running fullscreen app owns the alt screen.
        let scrollback_body = filtered_scrollback
            .strip_suffix(REPLAY_RESET_SUFFIX)
            .unwrap_or(&filtered_scrollback);
        pause_state.observe_output(scrollback_body);
        pause_state.observe_output(&filtered_tail);
        let was_alt = pause_state.is_alt_screen();
        let mut out = io::stdout().lock();
        let _ = out.write_all(b"\x1b[2J\x1b[H");
        if !filtered_scrollback.is_empty() {
            let _ = out.write_all(&filtered_scrollback);
        }
        if was_alt {
            // Re-enter the alternate screen so an already-running fullscreen app
            // (`vim`, `less`, `htop`) repaints on its own buffer.
            let _ = out.write_all(b"\x1b[?1049h");
        }
        if !filtered_tail.is_empty() {
            let _ = out.write_all(&filtered_tail);
        }
        let _ = out.flush();
        was_alt
    };

    let mut last_size = if initial_alt_screen {
        bounce_resize_for_repaint(&mut writer, host, terminal_id)
    } else {
        send_current_size(&mut writer, host, terminal_id)
    };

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
                                // If the copy-mode buffer overflowed, fetch a fresh
                                // sanitized capture while output is still paused so
                                // live output cannot interleave or reorder ahead of it.
                                let (overflowed, alt_active) = {
                                    let guard =
                                        pause_buffer.lock().unwrap_or_else(PoisonError::into_inner);
                                    (guard.is_overflowed(), guard.is_alt_screen())
                                };
                                let capture = if overflowed && !alt_active {
                                    fetch_filtered_capture(host, terminal_id)
                                } else {
                                    None
                                };
                                let needs_sigwinch_bounce = {
                                    let mut guard =
                                        pause_buffer.lock().unwrap_or_else(PoisonError::into_inner);
                                    guard.flush_and_resume(capture.as_deref()).unwrap_or(false)
                                };
                                // Force a SIGWINCH bounce when returning to a fullscreen app
                                // so `vim`/`less`/`htop` redraws its entire alternate screen.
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
                // is strictly serialized with copy-mode replay and resume.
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

fn fetch_filtered_capture(host: &mut HostClient, terminal_id: &TerminalId) -> Option<Vec<u8>> {
    let Ok(ReplyBody::Capture { bytes }) = host.call(Op::CaptureTerminal {
        id: terminal_id.clone(),
        max_bytes: Some(INITIAL_SCROLLBACK_BYTES),
    }) else {
        return None;
    };
    let mut filter = Osc52Filter::from_env();
    Some(filter.filter(&bytes))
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
    Ground {
        utf8_remaining: u8,
    },
    /// Saw UTF-8 lead byte `0xC2`; check whether the continuation byte forms
    /// U+009D (`0xC2 0x9D`, UTF-8-encoded C1 OSC introducer).
    Utf8C2,
    Esc,
    OscPrefix(Vec<u8>),
    DropOsc52 {
        esc_seen: bool,
        c2_seen: bool,
        dropped: usize,
    },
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
            state: Osc52State::Ground { utf8_remaining: 0 },
        }
    }

    pub(crate) fn filter(&mut self, input: &[u8]) -> Vec<u8> {
        if self.allow || input.is_empty() {
            return input.to_vec();
        }
        let mut out = Vec::with_capacity(input.len());
        for &byte in input {
            let state =
                std::mem::replace(&mut self.state, Osc52State::Ground { utf8_remaining: 0 });
            self.state = match state {
                Osc52State::Ground { utf8_remaining } => {
                    if utf8_remaining > 0 && (byte & 0xC0) == 0x80 {
                        // Valid UTF-8 continuation byte inside a 3/4-byte char
                        // (e.g. `0x9d` inside `”` = `e2 80 9d`): pass through.
                        out.push(byte);
                        Osc52State::Ground {
                            utf8_remaining: utf8_remaining - 1,
                        }
                    } else {
                        ground_byte(byte, &mut out)
                    }
                }
                Osc52State::Utf8C2 => match byte {
                    // `0xC2 0x9D` is UTF-8 for U+009D (C1 OSC introducer).
                    0x9d => Osc52State::OscPrefix(vec![0xc2, 0x9d]),
                    b if (b & 0xC0) == 0x80 => {
                        out.push(0xc2);
                        out.push(b);
                        Osc52State::Ground { utf8_remaining: 0 }
                    }
                    other => {
                        out.push(0xc2);
                        ground_byte(other, &mut out)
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
                        ground_byte(byte, &mut out)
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
                                c2_seen: false,
                                dropped: 0,
                            }
                        } else {
                            Osc52State::OscPrefix(buf)
                        }
                    } else {
                        out.extend_from_slice(&buf);
                        ground_byte(byte, &mut out)
                    }
                }
                Osc52State::DropOsc52 {
                    esc_seen,
                    c2_seen,
                    dropped,
                } => {
                    if byte == 0x07
                        || byte == 0x9c
                        || (esc_seen && byte == b'\\')
                        || (c2_seen && byte == 0x9c)
                        || dropped >= MAX_OSC52_DROP_BYTES
                    {
                        Osc52State::Ground { utf8_remaining: 0 }
                    } else {
                        Osc52State::DropOsc52 {
                            esc_seen: byte == 0x1b,
                            c2_seen: byte == 0xc2,
                            dropped: dropped.saturating_add(1),
                        }
                    }
                }
            };
        }
        out
    }
}

fn ground_byte(byte: u8, out: &mut Vec<u8>) -> Osc52State {
    match byte {
        0x1b => Osc52State::Esc,
        0x9d => Osc52State::OscPrefix(vec![0x9d]),
        0xC2 => Osc52State::Utf8C2,
        0xC3..=0xDF => {
            out.push(byte);
            Osc52State::Ground { utf8_remaining: 1 }
        }
        0xE0..=0xEF => {
            out.push(byte);
            Osc52State::Ground { utf8_remaining: 2 }
        }
        0xF0..=0xF4 => {
            out.push(byte);
            Osc52State::Ground { utf8_remaining: 3 }
        }
        _ => {
            out.push(byte);
            Osc52State::Ground { utf8_remaining: 0 }
        }
    }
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
