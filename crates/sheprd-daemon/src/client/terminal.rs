//! Attached `sheprd-acp pty-holder` terminal emulated on the client side using
//! `sheprd-terminal` (`Emulator` + `Surface`).

use std::{
    io::{BufReader, BufWriter, Write},
    sync::{Arc, Mutex, PoisonError},
    thread,
    time::{Duration, Instant},
};

use crossbeam_channel::{Receiver, RecvTimeoutError, Sender, TryRecvError, bounded};
use sheprd_backend::{
    ClientPaneInputEvent, Exit, History, HistoryAnswer, Role, Size, SurfaceUpdate, TerminalId,
};
use sheprd_terminal::{Emulator, Surface};

use crate::{
    Error, Result,
    client::daemon_client::DaemonClient,
    holder_protocol::{
        DaemonToHolder, HolderHello, HolderToDaemon, MAX_FRAME_SIZE, read_from_holder, read_hello,
        write_to_holder,
    },
    scrollback::sanitize_live_scrollback,
};

const INITIAL_SCROLLBACK_BYTES: usize = 512 * 1024;
const READER_QUEUE: usize = 256;
const SIZE_CHECK: Duration = Duration::from_millis(500);
const MAX_DRAIN_BATCH: usize = 128;

enum ReaderMsg {
    Output(Vec<u8>),
    ScrollbackChunk {
        bytes: Vec<u8>,
        eof: bool,
    },
    Exited {
        code: Option<i32>,
        signal: Option<i32>,
    },
    Disconnected,
    Wake,
}

/// One attached native Sheprd daemon terminal, emulated locally via
/// `sheprd_terminal::{Emulator, Surface}`.
pub struct SheprdTerminal {
    writer: Mutex<BufWriter<Box<dyn Write + Send>>>,
    closer: Arc<dyn Fn() + Send + Sync>,
    rx: Receiver<ReaderMsg>,
    wake: Sender<ReaderMsg>,
    emulator: Emulator,
    surface: Surface,
    role: Role,
    cell_w: u16,
    cell_h: u16,
    ended: bool,
    disconnected: bool,
    pending_exit: Option<Exit>,
    awaiting_scrollback: bool,
    scrollback_buf: Vec<u8>,
    client: DaemonClient,
    id: TerminalId,
    last_size_check: Instant,
}

impl SheprdTerminal {
    pub(super) fn attach(
        client: &DaemonClient,
        id: &TerminalId,
        size: Size,
        role: Role,
        scrollback: usize,
    ) -> Result<Self> {
        let stream = client.open_terminal_stream(id)?;
        let mut reader = BufReader::new(stream.reader);
        let mut writer = BufWriter::new(stream.writer);
        let closer = stream.closer;

        let (hello_tx, hello_rx) = bounded::<Result<HolderHello>>(1);
        let (tx, rx) = bounded::<ReaderMsg>(READER_QUEUE);
        let wake = tx.clone();
        let reader_tx = tx.clone();
        if let Err(err) = thread::Builder::new()
            .name(format!("sheprd-term-{}", id.as_str()))
            .spawn(move || {
                let hello = match read_hello(&mut reader) {
                    Ok(Some(hello)) => hello,
                    Ok(None) => {
                        let _ = hello_tx.send(Err(Error::Disconnected));
                        return;
                    }
                    Err(err) => {
                        let _ = hello_tx.send(Err(err));
                        return;
                    }
                };
                if hello_tx.send(Ok(hello)).is_err() {
                    return;
                }
                loop {
                    match read_from_holder(&mut reader) {
                        Ok(Some(HolderToDaemon::Output { bytes, .. })) => {
                            if reader_tx.send(ReaderMsg::Output(bytes)).is_err() {
                                break;
                            }
                        }
                        Ok(Some(HolderToDaemon::ScrollbackChunk { bytes, eof, .. })) => {
                            if reader_tx
                                .send(ReaderMsg::ScrollbackChunk { bytes, eof })
                                .is_err()
                            {
                                break;
                            }
                        }
                        Ok(Some(HolderToDaemon::Exited { code, signal })) => {
                            let _ = reader_tx.send(ReaderMsg::Exited { code, signal });
                            break;
                        }
                        Ok(Some(HolderToDaemon::Meta(_))) => {}
                        Ok(None) | Err(_) => {
                            let _ = reader_tx.send(ReaderMsg::Disconnected);
                            break;
                        }
                    }
                }
            })
        {
            (closer)();
            return Err(err.into());
        }

        // Bound the initial HolderHello read so a silent/wedged holder never
        // hangs desktop attach workers indefinitely; closing the stream unblocks
        // the reader thread immediately.
        let hello = match hello_rx.recv_timeout(client.connect_timeout()) {
            Ok(Ok(hello)) => hello,
            Ok(Err(err)) => {
                (closer)();
                return Err(err);
            }
            Err(RecvTimeoutError::Timeout) => {
                (closer)();
                return Err(Error::Timeout);
            }
            Err(RecvTimeoutError::Disconnected) => {
                (closer)();
                return Err(Error::Disconnected);
            }
        };

        let emulated = match role {
            Role::Active => size,
            Role::Observer => Size::new(hello.cols, hello.rows).unwrap_or(size),
        };
        let emulator = match role {
            Role::Active => Emulator::new(emulated, scrollback)
                .answering_graphics()
                .answering_status(),
            Role::Observer => Emulator::new(emulated, scrollback),
        };

        // Request initial scrollback replay from the holder's rotating ring-log.
        if let Err(err) = write_to_holder(
            &mut writer,
            &DaemonToHolder::ReadScrollback {
                max_bytes: INITIAL_SCROLLBACK_BYTES,
            },
        ) {
            (closer)();
            return Err(err);
        }
        if role == Role::Active {
            // Keep the daemon's recorded terminal dimensions current so
            // observer mirrors never revert back to the initial spawn size.
            let _ = client.resize_terminal(id, size.cols(), size.rows());
            if let Err(err) = write_to_holder(
                &mut writer,
                &DaemonToHolder::Resize {
                    cols: size.cols(),
                    rows: size.rows(),
                    pixel_w: 0,
                    pixel_h: 0,
                },
            ) {
                (closer)();
                return Err(err);
            }
        }

        Ok(Self {
            writer: Mutex::new(writer),
            closer,
            rx,
            wake,
            emulator,
            surface: Surface::default(),
            role,
            cell_w: 0,
            cell_h: 0,
            ended: false,
            disconnected: false,
            pending_exit: None,
            awaiting_scrollback: true,
            scrollback_buf: Vec::new(),
            client: client.clone(),
            id: id.clone(),
            last_size_check: Instant::now(),
        })
    }

    fn send_holder(&self, msg: &DaemonToHolder) -> Result<()> {
        let mut writer = self.writer.lock().unwrap_or_else(PoisonError::into_inner);
        write_to_holder(&mut *writer, msg)
    }

    fn drives(&self) -> bool {
        self.role == Role::Active
    }

    fn follow_size(&mut self) {
        if self.role != Role::Observer || self.last_size_check.elapsed() < SIZE_CHECK {
            return;
        }
        self.last_size_check = Instant::now();
        let size = self.client.list_state().ok().and_then(|state| {
            state
                .terminals
                .iter()
                .find(|record| record.id == self.id)
                .and_then(|record| Size::new(record.cols, record.rows).ok())
        });
        if let Some(size) = size
            && size != self.emulator.size()
        {
            self.emulator.resize(size);
        }
    }

    fn handle_message(&mut self, msg: ReaderMsg) {
        match msg {
            ReaderMsg::ScrollbackChunk { bytes, eof } => {
                let room = MAX_FRAME_SIZE.saturating_sub(self.scrollback_buf.len());
                if room > 0 && !bytes.is_empty() {
                    let take = room.min(bytes.len());
                    self.scrollback_buf.extend_from_slice(&bytes[..take]);
                }
                if eof {
                    self.awaiting_scrollback = false;
                    let replay = std::mem::take(&mut self.scrollback_buf);
                    if !replay.is_empty() {
                        let sanitized = sanitize_live_scrollback(&replay);
                        self.emulator.feed(&sanitized);
                    }
                }
            }
            ReaderMsg::Output(bytes) => {
                // `pty-holder` appends every `Output` to its ring-log on its
                // single event loop before servicing `ReadScrollback`, so any
                // live `Output` frames arriving before `ScrollbackChunk` EOF
                // are already contained in the replay.
                if !self.awaiting_scrollback {
                    self.emulator.feed(&bytes);
                }
            }
            ReaderMsg::Exited { code, signal } => {
                self.ended = true;
                self.pending_exit = Some(Exit {
                    code: code.or_else(|| signal.map(|sig| 128 + sig)),
                });
            }
            ReaderMsg::Disconnected => {
                if !self.ended {
                    self.disconnected = true;
                }
            }
            ReaderMsg::Wake => {}
        }
    }

    fn drain_messages(&mut self, timeout: Duration) {
        if self.ended || self.disconnected {
            return;
        }
        let first = match self.rx.recv_timeout(timeout) {
            Ok(msg) => Some(msg),
            Err(RecvTimeoutError::Timeout) => None,
            Err(RecvTimeoutError::Disconnected) => {
                self.disconnected = true;
                None
            }
        };
        if let Some(msg) = first {
            self.handle_message(msg);
        }
        for _ in 1..MAX_DRAIN_BATCH {
            if self.ended || self.disconnected {
                break;
            }
            match self.rx.try_recv() {
                Ok(msg) => self.handle_message(msg),
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => {
                    self.disconnected = true;
                    break;
                }
            }
        }
    }
}

impl Drop for SheprdTerminal {
    fn drop(&mut self) {
        // Closing our socket detaches this viewer only; the detached pty-holder
        // and its shell keep running.
        (self.closer)();
    }
}

impl sheprd_backend::Terminal for SheprdTerminal {
    type Error = Error;

    fn input(&mut self, input: &ClientPaneInputEvent) -> Result<()> {
        let bytes = self.emulator.input_bytes(input, self.role);
        if bytes.is_empty() || self.ended {
            return Ok(());
        }
        self.send_holder(&DaemonToHolder::Input { bytes })
    }

    fn resize(&mut self, size: Size) -> Result<()> {
        if !self.drives() {
            return Ok(());
        }
        self.emulator.resize(size);
        if self.ended {
            return Ok(());
        }
        let pixel_w = size.cols().saturating_mul(self.cell_w);
        let pixel_h = size.rows().saturating_mul(self.cell_h);
        // Update daemon's persisted size record first so observer mirrors see
        // the new dimensions, then apply pixel-aware resize directly on holder.
        let _ = self
            .client
            .resize_terminal(&self.id, size.cols(), size.rows());
        self.send_holder(&DaemonToHolder::Resize {
            cols: size.cols(),
            rows: size.rows(),
            pixel_w,
            pixel_h,
        })
    }

    fn focus(&mut self, focused: bool) -> Result<()> {
        if self.drives() && !self.ended && self.emulator.modes().focus_reporting {
            let seq = if focused { b"\x1b[I" } else { b"\x1b[O" }.to_vec();
            self.send_holder(&DaemonToHolder::Input { bytes: seq })?;
        }
        Ok(())
    }

    fn cell_pixels(&mut self, width: u16, height: u16) -> Result<()> {
        self.cell_w = width;
        self.cell_h = height;
        self.emulator
            .set_cell_pixels(u32::from(width), u32::from(height));
        if self.drives() && !self.ended {
            let size = self.emulator.size();
            self.send_holder(&DaemonToHolder::Resize {
                cols: size.cols(),
                rows: size.rows(),
                pixel_w: size.cols().saturating_mul(width),
                pixel_h: size.rows().saturating_mul(height),
            })?;
        }
        Ok(())
    }

    fn next(&mut self, timeout: Duration) -> Result<Vec<SurfaceUpdate>> {
        if self.disconnected {
            return Err(Error::Disconnected);
        }
        if self.ended && self.pending_exit.is_none() {
            let mut updates = Vec::new();
            self.emulator.end_sync();
            self.surface.push_view(&mut self.emulator, &mut updates);
            return Ok(updates);
        }

        let effective_timeout = self.surface.timeout(timeout);
        self.follow_size();
        self.drain_messages(effective_timeout);

        if self.drives() && !self.ended && !self.disconnected {
            let replies = self.emulator.take_replies();
            if !replies.is_empty() {
                let _ = self.send_holder(&DaemonToHolder::Input { bytes: replies });
            }
        }

        let mut updates = self
            .surface
            .updates(&mut self.emulator, self.ended || self.disconnected);
        if let Some(exit) = self.pending_exit.take() {
            updates.push(SurfaceUpdate::Ended(exit));
        } else if self.disconnected && updates.is_empty() {
            return Err(Error::Disconnected);
        }
        Ok(updates)
    }

    fn history(&mut self, request: &History) -> Result<HistoryAnswer> {
        Ok(self.emulator.history(request)?)
    }

    fn waker(&self) -> Option<Arc<dyn Fn() + Send + Sync>> {
        let wake = self.wake.clone();
        Some(Arc::new(move || {
            let _ = wake.try_send(ReaderMsg::Wake);
        }))
    }
}
