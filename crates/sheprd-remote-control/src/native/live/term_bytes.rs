//! A terminal followed as raw output (`term_attach`), for a phone that runs
//! its own emulator. A Herdr 2 pane's output is forwarded as the core sends
//! it: the attach's first paint goes out with `reset`, then live chunks,
//! within [`WINDOW`] bytes the phone has not acknowledged. Past that the
//! view lets the attach go, and once the phone has applied everything sent
//! it attaches again, whose fresh paint replaces the backlog. The terminal
//! is held at the phone's size as a `term_screen` view holds it.
//!
//! Herdr 1, tmux and Sheprd panes are read as cell screens: [`screens`]
//! reads them as a `term_screen` view does and paints them as bytes, the
//! whole screen with `reset` and then only what changed, through the same
//! follower, window and resync. A pane whose screen cannot be read answers
//! `term_unsupported`, and the phone follows it with `subscribe` instead.

use super::{
    super::wire::{ClientMessage, ServerMessage, TermSize, View},
    Outbound, SCROLL_QUEUE, TermControl, Views, term_size,
};
use crate::{
    control::DeviceId,
    hub::{Hub, pane_backend},
    web::{Shared, attention::Watching},
};
use sheprd_backend::TerminalBackend;
use std::time::Duration;
use tokio::sync::{mpsc, watch};

/// Bytes sent and not yet acknowledged before a view stops sending, as
/// herdr-core grants a viewer.
pub(super) const WINDOW: u64 = 256 * 1024;
/// The most bytes one `term_bytes` carries; a larger chunk is split.
pub(super) const MAX_MESSAGE: usize = 64 * 1024;
/// History lines each paint carries above the screen. A phone keeps only
/// what arrives after it attached, so a modest amount keeps paints small.
const PAINT_HISTORY: u32 = 200;
/// How long a reader waits for output before it checks the view still runs.
const READ_WAIT: Duration = Duration::from_millis(100);
/// Chunks a reader holds before it waits for the view.
const CHUNK_QUEUE: usize = 4;
/// The pause before attaching again after an attach ended, so an exited
/// program's view sees it leave the layout rather than reattach at once.
const REATTACH: Duration = Duration::from_millis(250);
/// Attaches in a row that end before anything arrives, after which the
/// view gives up.
const MAX_EMPTY_ATTACHES: u32 = 3;
/// What the phone hears when it acknowledges a terminal it does not follow
/// as bytes; dropped silently instead, as the view may just have ended.
const NOT_ATTACHED: &str = "this terminal is not followed as bytes";

/// What a followed pane's attach delivered.
#[derive(Debug, Default)]
pub(super) struct Output {
    pub(super) bytes: Vec<u8>,
    /// Nothing follows: the program ended or the connection dropped.
    pub(super) ended: bool,
}

/// An attach's output, and the size its bytes are for.
pub(super) struct Opened {
    pub(super) output: mpsc::Receiver<Output>,
    pub(super) size: Option<TermSize>,
}

/// The pane a view follows, as the follower sees it: a trait, so the
/// credit and resync logic is tested without a daemon.
pub(super) trait Panes: Send {
    /// Whether the pane is still in the layout.
    fn present(&self) -> bool;
    /// Holds the terminal at `size`, or lets it go back to its layout size.
    fn hold(&mut self, size: Option<TermSize>) -> impl Future<Output = ()> + Send;
    /// Attaches anew: the first output is a paint of the whole screen.
    fn open(&mut self) -> impl Future<Output = Result<Opened, String>> + Send;
    /// Turns the wheel for a program that reads it.
    fn wheel(&mut self, lines: i32) -> impl Future<Output = ()> + Send;
}

/// The bytes sent on one view and how many the phone acknowledged. `seq`
/// counts every byte sent since the view started, resets included.
#[derive(Debug, Default)]
pub(super) struct Credit {
    sent: u64,
    acked: u64,
    /// Output was dropped because the window was full; the phone gets a
    /// fresh paint once it has applied everything sent.
    behind: bool,
}

impl Credit {
    /// Takes the phone's acknowledgement of everything through `seq`; one
    /// past what was sent, or older than one before, changes nothing.
    pub(super) fn ack(&mut self, seq: u64) {
        if seq <= self.sent {
            self.acked = self.acked.max(seq);
        }
    }

    pub(super) fn unacked(&self) -> u64 {
        self.sent - self.acked
    }

    /// Whether more may go out now.
    pub(super) fn open(&self) -> bool {
        !self.behind && self.unacked() < WINDOW
    }

    /// Counts `len` bytes sent and returns the `seq` they end at.
    pub(super) fn send(&mut self, len: usize) -> u64 {
        self.sent += u64::try_from(len).unwrap_or(u64::MAX);
        self.sent
    }

    /// Whether the view fell behind and the phone has since applied every
    /// byte sent, so a fresh paint may go.
    pub(super) fn caught_up(&self) -> bool {
        self.behind && self.acked == self.sent
    }
}

/// Starts, resizes, acknowledges or stops a terminal followed as bytes;
/// what the phone hears back, if anything.
pub(super) fn handle(
    state: &Shared,
    device: &DeviceId,
    views: &mut Views,
    message: ClientMessage,
    outbound: &Outbound,
) -> Option<ServerMessage> {
    match message {
        ClientMessage::TermAttach {
            pane,
            columns,
            rows,
        } => attach(
            state,
            device,
            views,
            pane,
            TermSize {
                cols: columns,
                rows,
            },
            outbound,
        ),
        ClientMessage::TermDetach { pane } => {
            if views.term(&pane).is_some_and(|term| term.acks.is_some()) {
                tracing::debug!(pane, "a phone stopped following a terminal as bytes");
                views.stop(&View::Term { pane });
            }
            None
        }
        ClientMessage::TermAck { pane, seq } => {
            match views.term(&pane).and_then(|term| term.acks.as_ref()) {
                // The latest ack as sent: `Credit::ack` keeps progress
                // forward and ignores one past what this view sent (a stale
                // one from before a reconnect), which must not hide the
                // smaller, valid ones after it.
                Some(acks) => {
                    acks.send_if_modified(|held| {
                        let changed = seq != *held;
                        *held = seq;
                        changed
                    });
                }
                None => tracing::trace!(pane, NOT_ATTACHED),
            }
            None
        }
        _ => None,
    }
}

fn attach(
    state: &Shared,
    device: &DeviceId,
    views: &mut Views,
    pane: String,
    size: TermSize,
    outbound: &Outbound,
) -> Option<ServerMessage> {
    let view = View::Term { pane: pane.clone() };
    let error = |message: &str| ServerMessage::Error {
        message: message.to_owned(),
        view: Some(view.clone()),
    };
    if state.hub.layout().terminal(&pane).is_none() {
        return Some(error("no such terminal"));
    }
    if !Hub::reads_screens(&pane) {
        tracing::debug!(pane, "a phone asked for bytes of a terminal that has none");
        return Some(ServerMessage::TermUnsupported { pane });
    }
    // A size out of range follows at the layout's size instead, which the
    // paint's `reset` reports. No error: on a terminal view the phone takes
    // one as the end of the stream, and this one goes on.
    let size = size.is_valid().then_some(size);
    if size.is_none() {
        tracing::debug!(
            pane,
            "a phone's terminal size is out of range; following at the layout's"
        );
    }
    // Attached already: a new size resizes and paints afresh.
    if let Some(term) = views.term(&pane).filter(|term| term.acks.is_some()) {
        term.size.send_replace(size);
        return None;
    }
    let Some(gave_way) = views.admit(&view, false) else {
        return Some(error("too many views on one connection"));
    };
    if let Some(gave_way) = gave_way {
        // As for a subscription: the phone follows that chat again when a
        // screen opens it.
        let _ = outbound.try_send(ServerMessage::Error {
            message: super::GAVE_WAY.into(),
            view: Some(gave_way),
        });
    }
    tracing::debug!(pane, ?size, "a phone follows a terminal as bytes");
    let (size_tx, size_rx) = watch::channel(size);
    let (scrolls, scrolled) = mpsc::channel(SCROLL_QUEUE);
    let (acks, acked) = watch::channel(0);
    let watching = Watching::new(state, &pane);
    let (state, name, outbound) = (state.clone(), pane.clone(), outbound.clone());
    let device = device.clone();
    let task = async move {
        let _watching = watching;
        match pane_backend(&name) {
            TerminalBackend::Core => {
                let panes = HubPane {
                    state,
                    pane: name.clone(),
                    sizing: term_size::Sizing::default(),
                };
                follow(panes, name, size_rx, acked, scrolled, outbound).await;
            }
            TerminalBackend::Herdr | TerminalBackend::Sheprd | TerminalBackend::Tmux => {
                let screens = screens::HubScreens::new(state, device, name.clone());
                let panes = screens::Painted::new(screens);
                follow(panes, name, size_rx, acked, scrolled, outbound).await;
            }
        }
    };
    views.start(view, false, task);
    views.terms.insert(
        pane,
        TermControl {
            size: size_tx,
            scrolls,
            acks: Some(acks),
        },
    );
    None
}

/// Sends `pane`'s output until the phone or the pane goes away. Each
/// attach's first chunk is its paint, sent with `reset` whatever the
/// window; after that, output that finds the window full lets the attach
/// go until the phone has caught up, and a new attach paints afresh. A new
/// size holds the terminal at it and paints afresh too.
pub(super) async fn follow<P: Panes>(
    mut panes: P,
    pane: String,
    mut size: watch::Receiver<Option<TermSize>>,
    mut acks: watch::Receiver<u64>,
    mut scrolls: mpsc::Receiver<i32>,
    out: Outbound,
) {
    let view = View::Term { pane: pane.clone() };
    let mut credit = Credit::default();
    let mut attached: Option<Opened> = None;
    let mut painted = false;
    let mut empty_attaches = 0;
    loop {
        if attached.is_none() && !credit.behind {
            if !panes.present() {
                tracing::info!(pane, "a terminal followed as bytes left the layout");
                let _ = out.send(ServerMessage::Reload { view }).await;
                return;
            }
            let wanted = *size.borrow_and_update();
            panes.hold(wanted).await;
            match panes.open().await {
                Ok(opened) => {
                    attached = Some(opened);
                    painted = false;
                }
                Err(message) => {
                    tracing::info!(pane, message, "a terminal could not be followed as bytes");
                    let message = ServerMessage::Error {
                        message: format!("This terminal could not be followed: {message}"),
                        view: Some(view),
                    };
                    let _ = out.send(message).await;
                    return;
                }
            }
        }
        tokio::select! {
            output = next(&mut attached) => {
                let Some(opened) = attached.as_ref() else { continue };
                let reset = !painted;
                let size = opened.size;
                let ended = output.as_ref().is_none_or(|output| output.ended);
                let bytes = output.map(|output| output.bytes).unwrap_or_default();
                if !bytes.is_empty() {
                    painted = true;
                    empty_attaches = 0;
                    match send(&out, &pane, &mut credit, &bytes, reset.then_some(size)).await {
                        Sent::All => {}
                        Sent::Behind => {
                            tracing::debug!(pane, "a phone fell behind a terminal; it is painted afresh once it catches up");
                            credit.behind = true;
                            attached = None;
                        }
                        Sent::Gone => return,
                    }
                }
                if ended && attached.is_some() {
                    attached = None;
                    if !painted {
                        empty_attaches += 1;
                    }
                    if empty_attaches >= MAX_EMPTY_ATTACHES {
                        let message = ServerMessage::Error {
                            message: "This terminal's output ended".to_owned(),
                            view: Some(view),
                        };
                        let _ = out.send(message).await;
                        return;
                    }
                    tokio::time::sleep(REATTACH).await;
                }
            }
            changed = acks.changed() => {
                if changed.is_err() {
                    return;
                }
                credit.ack(*acks.borrow_and_update());
                if credit.caught_up() {
                    credit.behind = false;
                }
            }
            changed = size.changed() => {
                if changed.is_err() {
                    return;
                }
                // Attached again below, held at the new size first.
                attached = None;
            }
            Some(lines) = scrolls.recv() => panes.wheel(lines).await,
            () = out.closed() => return,
        }
    }
}

/// The next output of the attach, or never without one.
async fn next(attached: &mut Option<Opened>) -> Option<Output> {
    match attached {
        Some(opened) => opened.output.recv().await,
        None => std::future::pending().await,
    }
}

enum Sent {
    All,
    /// The window filled before everything went; the rest was dropped.
    Behind,
    Gone,
}

/// Sends `bytes` in pieces of at most [`MAX_MESSAGE`]. A paint (`reset`
/// with the size it is for) goes whole whatever the window: the phone
/// needs all of it, and it replaces whatever the phone held.
async fn send(
    out: &Outbound,
    pane: &str,
    credit: &mut Credit,
    bytes: &[u8],
    reset: Option<Option<TermSize>>,
) -> Sent {
    for (index, piece) in bytes.chunks(MAX_MESSAGE).enumerate() {
        if reset.is_none() && !credit.open() {
            return Sent::Behind;
        }
        let first_of_paint = reset.filter(|_| index == 0);
        let size = first_of_paint.flatten();
        let message = ServerMessage::TermBytes {
            pane: pane.to_owned(),
            seq: credit.send(piece.len()),
            reset: first_of_paint.is_some(),
            data: piece.to_vec(),
            columns: size.map(|size| size.cols),
            rows: size.map(|size| size.rows),
        };
        if out.send(message).await.is_err() {
            return Sent::Gone;
        }
    }
    Sent::All
}

/// A Herdr 2 pane, held through the hub's shared screen and watched by an
/// attach of its own.
struct HubPane {
    state: Shared,
    pane: String,
    /// Dropped with the view, which lets the core size the terminal back.
    sizing: term_size::Sizing,
}

impl Panes for HubPane {
    fn present(&self) -> bool {
        self.state.hub.layout().terminal(&self.pane).is_some()
    }

    async fn hold(&mut self, size: Option<TermSize>) {
        self.sizing.apply(&self.state, &self.pane, size).await;
    }

    async fn open(&mut self) -> Result<Opened, String> {
        let attachment = self
            .state
            .hub
            .observe_terminal(&self.pane, PAINT_HISTORY)
            .await
            .map_err(|error| error.to_string())?;
        let size = TermSize {
            cols: attachment.terminal.cols,
            rows: attachment.terminal.rows,
        };
        let (chunks, output) = mpsc::channel(CHUNK_QUEUE);
        std::thread::Builder::new()
            .name("term-bytes".into())
            .spawn(move || read(&attachment, &chunks))
            .map_err(|error| error.to_string())?;
        Ok(Opened {
            output,
            size: size.is_valid().then_some(size),
        })
    }

    async fn wheel(&mut self, lines: i32) {
        // A program that reads no wheel leaves the phone to scroll its own
        // history.
        if let Err(error) = self.state.hub.wheel(&self.pane, lines).await {
            tracing::debug!(%error, "terminal wheel not sent");
        }
    }
}

/// Reads `attachment` until it ends or the view stops taking its output;
/// dropping it then closes the attach.
fn read(attachment: &sheprd_core_client::Attachment, chunks: &mpsc::Sender<Output>) {
    loop {
        let (bytes, ended) = match attachment.read(READ_WAIT) {
            Ok(chunk) => (chunk.bytes, chunk.end.is_some()),
            Err(error) => {
                tracing::debug!(%error, "a terminal's bytes could not be read");
                (Vec::new(), true)
            }
        };
        if (!bytes.is_empty() || ended) && chunks.blocking_send(Output { bytes, ended }).is_err() {
            return;
        }
        if ended || chunks.is_closed() {
            return;
        }
    }
}

mod screens;
#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests;
