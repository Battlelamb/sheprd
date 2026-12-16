//! Emulated screen cache for `sheprd-acp daemon` terminals viewed from a phone
//! or web client.
//!
//! Mirrors `hub/core/screen.rs` so `pane.read` (including `source: "recent"`,
//! `scroll`, `since`, and ANSI rendering), `pane.send_text` (bracketed paste
//! mode), and `pane.send_keys` (Herdr/phone lowercase key syntax + modifiers +
//! function keys) follow the exact same contract as `herdr-core`.

use std::{
    collections::HashMap,
    io::{BufReader, BufWriter, Write},
    sync::{
        Arc, Mutex, OnceLock, PoisonError,
        mpsc::{Receiver, RecvTimeoutError, TryRecvError, sync_channel},
    },
    thread,
    time::{Duration, Instant},
};

use serde_json::{Value, json};
use sheprd_backend::{ClientPaneInputEvent, Size, TerminalId};
use sheprd_daemon::{
    client::DaemonClient,
    holder_protocol::{
        DaemonToHolder, HolderHello, HolderToDaemon, MAX_FRAME_SIZE, read_from_holder, read_hello,
        write_to_holder,
    },
    scrollback::sanitize_live_scrollback,
};
use sheprd_terminal::Emulator;

use super::parse_terminal_pane;
use crate::hub::{ApiMethod, Error, Result, core};

const HISTORY: usize = 10_000;
const INITIAL_SCROLLBACK_BYTES: usize = 512 * 1024;
const SCREEN_IDLE_TTL: Duration = Duration::from_secs(30);
const SCROLLBACK_WAIT: Duration = Duration::from_secs(2);
const READER_QUEUE: usize = 256;
const MAX_DRAIN_FRAMES: usize = 256;

enum ReaderMsg {
    ScrollbackChunk { bytes: Vec<u8>, eof: bool },
    Output(Vec<u8>),
    Ended,
}

struct SheprdScreen {
    emulator: Emulator,
    lines: core::lines::Lines,
    writer: BufWriter<Box<dyn Write + Send>>,
    closer: Arc<dyn Fn() + Send + Sync>,
    rx: Receiver<ReaderMsg>,
    touched: Instant,
    awaiting_scrollback: bool,
    scrollback_buf: Vec<u8>,
    lost: bool,
}

impl Drop for SheprdScreen {
    fn drop(&mut self) {
        (self.closer)();
    }
}

impl SheprdScreen {
    fn attach(client: &DaemonClient, id: &TerminalId) -> Result<Self> {
        let stream = client.open_terminal_stream(id)?;
        let mut reader = BufReader::new(stream.reader);
        let mut writer = BufWriter::new(stream.writer);
        let closer = stream.closer;

        let (hello_tx, hello_rx) = sync_channel::<std::result::Result<HolderHello, Error>>(1);
        let (tx, rx) = sync_channel::<ReaderMsg>(READER_QUEUE);
        if thread::Builder::new()
            .name(format!("sheprd-rc-screen-{}", id.as_str()))
            .spawn(move || {
                let hello = match read_hello(&mut reader) {
                    Ok(Some(hello)) => hello,
                    Ok(None) => {
                        let _ = hello_tx.send(Err(Error::NotConnected));
                        return;
                    }
                    Err(err) => {
                        let _ = hello_tx.send(Err(Error::from(err)));
                        return;
                    }
                };
                if hello_tx.send(Ok(hello)).is_err() {
                    return;
                }
                loop {
                    match read_from_holder(&mut reader) {
                        Ok(Some(HolderToDaemon::ScrollbackChunk { bytes, eof, .. })) => {
                            if tx.send(ReaderMsg::ScrollbackChunk { bytes, eof }).is_err() {
                                break;
                            }
                        }
                        Ok(Some(HolderToDaemon::Output { bytes, .. })) => {
                            if tx.send(ReaderMsg::Output(bytes)).is_err() {
                                break;
                            }
                        }
                        Ok(Some(HolderToDaemon::Meta(_))) => {}
                        Ok(Some(HolderToDaemon::Exited { .. }) | None) | Err(_) => {
                            let _ = tx.send(ReaderMsg::Ended);
                            break;
                        }
                    }
                }
            })
            .is_err()
        {
            (closer)();
            return Err(Error::NotConnected);
        }

        // Bound the initial HolderHello read and close the stream on timeout so
        // a silent holder never stalls a phone screen request indefinitely.
        let hello = match hello_rx.recv_timeout(client.connect_timeout()) {
            Ok(Ok(hello)) => hello,
            Ok(Err(err)) => {
                (closer)();
                return Err(err);
            }
            Err(RecvTimeoutError::Timeout) => {
                (closer)();
                return Err(Error::from(sheprd_daemon::Error::Timeout));
            }
            Err(RecvTimeoutError::Disconnected) => {
                (closer)();
                return Err(Error::NotConnected);
            }
        };
        let size = match Size::new(hello.cols, hello.rows).or_else(|_| Size::new(80, 24)) {
            Ok(size) => size,
            Err(_) => {
                (closer)();
                return Err(Error::Response);
            }
        };

        if let Err(err) = write_to_holder(
            &mut writer,
            &DaemonToHolder::ReadScrollback {
                max_bytes: INITIAL_SCROLLBACK_BYTES,
            },
        ) {
            (closer)();
            return Err(err.into());
        }

        let mut screen = Self {
            emulator: Emulator::new(size, HISTORY),
            lines: core::lines::Lines::default(),
            writer,
            closer,
            rx,
            touched: Instant::now(),
            awaiting_scrollback: true,
            scrollback_buf: Vec::new(),
            lost: false,
        };
        screen.wait_initial_scrollback();
        Ok(screen)
    }

    fn wait_initial_scrollback(&mut self) {
        let deadline = Instant::now() + SCROLLBACK_WAIT;
        while self.awaiting_scrollback && !self.lost {
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                break;
            }
            match self.rx.recv_timeout(remaining) {
                Ok(msg) => self.apply_msg(msg),
                Err(RecvTimeoutError::Timeout) => break,
                Err(RecvTimeoutError::Disconnected) => {
                    self.lost = true;
                    break;
                }
            }
        }
    }

    fn apply_msg(&mut self, msg: ReaderMsg) {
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
                        self.lines
                            .pushed(core::screen::feed(&mut self.emulator, &sanitized));
                    }
                }
            }
            ReaderMsg::Output(bytes) => {
                // Discard live output racing ahead of ReadScrollback so it is
                // not duplicated ahead of older scrollback.
                if !self.awaiting_scrollback && !bytes.is_empty() {
                    self.lines
                        .pushed(core::screen::feed(&mut self.emulator, &bytes));
                }
            }
            ReaderMsg::Ended => {
                self.lost = true;
            }
        }
    }

    fn drain(&mut self) {
        for _ in 0..MAX_DRAIN_FRAMES {
            if self.lost {
                break;
            }
            match self.rx.try_recv() {
                Ok(msg) => self.apply_msg(msg),
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => {
                    self.lost = true;
                    break;
                }
            }
        }
        self.emulator.take_events();
    }

    fn sync_size(&mut self, client: &DaemonClient, id: &TerminalId) {
        if let Ok(state) = client.list_state()
            && let Some(rec) = state.terminals.iter().find(|t| t.id == *id)
            && let Ok(size) = Size::new(rec.cols, rec.rows)
        {
            self.lines.resize(&mut self.emulator, size, HISTORY);
        }
    }

    fn send_event(&mut self, event: &ClientPaneInputEvent) -> Result<()> {
        if self.lost {
            return Err(Error::NotConnected);
        }
        let bytes = self.emulator.encode(event);
        if bytes.is_empty() {
            return Ok(());
        }
        write_to_holder(&mut self.writer, &DaemonToHolder::Input { bytes })?;
        Ok(())
    }

    fn expired(&self) -> bool {
        self.lost || self.touched.elapsed() > SCREEN_IDLE_TTL
    }
}

type PaneSlot = Arc<Mutex<Option<SheprdScreen>>>;

fn pool() -> &'static Mutex<HashMap<TerminalId, PaneSlot>> {
    static POOL: OnceLock<Mutex<HashMap<TerminalId, PaneSlot>>> = OnceLock::new();
    POOL.get_or_init(|| Mutex::new(HashMap::new()))
}

pub(super) fn evict(id: &TerminalId) {
    let removed = {
        let mut guard = pool().lock().unwrap_or_else(PoisonError::into_inner);
        guard.remove(id)
    };
    if let Some(slot) = removed {
        let mut screen = slot.lock().unwrap_or_else(PoisonError::into_inner);
        *screen = None;
    }
}

/// Parses Herdr/phone key syntax (`enter`, `up`, `ctrl+c`, `alt+x`, `f5`, `a`)
/// as well as case-insensitive aliases (`Enter`, `Return`, `C-c`, `Esc`).
pub(super) fn parse_key_event(raw: &str) -> Result<ClientPaneInputEvent> {
    if let Ok(event) = core::screen::key_event(raw) {
        return Ok(event);
    }
    let normalized = normalize_key_alias(raw);
    core::screen::key_event(&normalized)
}

fn normalize_key_alias(raw: &str) -> String {
    if let Some(rest) = raw.strip_prefix("C-").or_else(|| raw.strip_prefix("c-")) {
        return format!("ctrl+{}", rest.to_ascii_lowercase());
    }
    let lower = raw.to_ascii_lowercase();
    match lower.as_str() {
        "return" => "enter".to_owned(),
        "escape" => "esc".to_owned(),
        "bspace" => "backspace".to_owned(),
        _ => lower,
    }
}

pub(super) fn call(client: &DaemonClient, method: ApiMethod, params: &Value) -> Result<Value> {
    let pane = params["pane_id"].as_str().ok_or(Error::UnknownChat)?;
    let id = parse_terminal_pane(pane)?;

    // Hold the pool map lock only long enough to prune idle slots and fetch
    // this pane's slot; all socket I/O and emulation run under the per-pane
    // lock so one slow pane never blocks reads or writes to another pane.
    let slot = {
        let mut guard = pool().lock().unwrap_or_else(PoisonError::into_inner);
        guard.retain(|_, entry| match entry.try_lock() {
            Ok(screen) => screen.as_ref().is_some_and(|s| !s.expired()),
            Err(_) => true,
        });
        Arc::clone(
            guard
                .entry(id.clone())
                .or_insert_with(|| Arc::new(Mutex::new(None))),
        )
    };

    let mut slot_guard = slot.lock().unwrap_or_else(PoisonError::into_inner);
    if slot_guard.as_ref().is_none_or(SheprdScreen::expired) {
        *slot_guard = None;
        *slot_guard = Some(SheprdScreen::attach(client, &id)?);
    }
    let screen = slot_guard.as_mut().ok_or(Error::NotConnected)?;
    screen.touched = Instant::now();
    screen.sync_size(client, &id);
    screen.drain();

    let result = match method {
        ApiMethod::PaneRead => Ok(core::screen::read(
            &mut screen.emulator,
            params,
            &screen.lines,
        )),
        ApiMethod::PaneSendText => {
            let text = params["text"].as_str().ok_or(Error::Response)?;
            screen.send_event(&ClientPaneInputEvent::Paste(text.to_owned()))?;
            Ok(json!({}))
        }
        ApiMethod::PaneSendKeys => {
            let keys = params["keys"].as_array().ok_or(Error::Response)?;
            for key in keys {
                let name = key.as_str().ok_or(Error::Response)?;
                let event = parse_key_event(name)?;
                screen.send_event(&event)?;
            }
            Ok(json!({}))
        }
        ApiMethod::PaneSendInput => {
            if let Some(text) = params["text"].as_str()
                && !text.is_empty()
            {
                screen.send_event(&ClientPaneInputEvent::Paste(text.to_owned()))?;
            }
            if let Some(keys) = params["keys"].as_array() {
                for key in keys {
                    if let Some(name) = key.as_str() {
                        let event = parse_key_event(name)?;
                        screen.send_event(&event)?;
                    }
                }
            }
            Ok(json!({}))
        }
        _ => Err(Error::Response),
    };
    let should_evict = result.is_err() || screen.lost;
    if should_evict {
        *slot_guard = None;
    }
    drop(slot_guard);
    if should_evict {
        let mut guard = pool().lock().unwrap_or_else(PoisonError::into_inner);
        if guard
            .get(&id)
            .is_some_and(|current| Arc::ptr_eq(current, &slot))
        {
            guard.remove(&id);
        }
    }
    result
}
