//! A Herdr 1 pane followed as bytes. Herdr 1 gives only cell screens
//! (`pane.read`), so each attach reads the screen as a `term_screen` view
//! does, on a timer and at once after typing ([`Pace`]), parses it with
//! [`ansi::parse`], and hands the follower what [`vt_paint::paint`] draws:
//! the whole screen first, then only what changed, and nothing when
//! nothing did. The follower counts, windows and resyncs these bytes as it
//! does a Herdr 2 pane's output: a new attach is a fresh paint.

use super::{
    super::{SCREEN_FAILURES, TermSize, term_size},
    CHUNK_QUEUE, Opened, Output, Panes,
};
use crate::{
    ansi, vt_paint,
    web::{Pace, Shared, read_scrolled},
};
use std::sync::Arc;
use tokio::sync::{Mutex, mpsc};
use unicode_width::UnicodeWidthChar as _;

/// Where a Herdr 1 view's screens come from: a trait, so attaches, diffs
/// and resizes are tested without Herdr.
pub(super) trait Screens: Send {
    type Reader: Reader;
    /// Whether the pane is still in the layout.
    fn present(&self) -> bool;
    /// Holds the terminal at `size`, or lets it go back to its layout size.
    fn hold(&mut self, size: Option<TermSize>) -> impl Future<Output = ()> + Send;
    /// Scrolls the terminal `lines`, up toward its history when positive.
    fn scroll(&mut self, lines: i32) -> impl Future<Output = ()> + Send;
    /// A reader for one attach.
    fn reader(&self) -> Self::Reader;
}

/// One attach's reads of the screen.
pub(super) trait Reader: Send + 'static {
    /// Whether the pane is still in the layout.
    fn present(&self) -> bool;
    /// The screen as SGR-colored lines.
    fn read(&mut self) -> impl Future<Output = Result<String, String>> + Send;
    /// Waits until the screen is due to be read again.
    fn wait(&mut self) -> impl Future<Output = ()> + Send;
}

/// A pane whose screens are painted as bytes.
pub(super) struct Painted<S> {
    screens: S,
    /// The size the terminal is held at, which each attach paints for.
    held: Option<TermSize>,
}

impl<S> Painted<S> {
    pub(super) fn new(screens: S) -> Self {
        Self {
            screens,
            held: None,
        }
    }
}

impl<S: Screens> Panes for Painted<S> {
    fn present(&self) -> bool {
        self.screens.present()
    }

    async fn hold(&mut self, size: Option<TermSize>) {
        self.held = size;
        self.screens.hold(size).await;
    }

    async fn open(&mut self) -> Result<Opened, String> {
        let mut reader = self.screens.reader();
        let text = reader.read().await?;
        let frame = Frame::new(self.held, &text);
        let (chunks, output) = mpsc::channel(CHUNK_QUEUE);
        let paint = Output {
            bytes: vt_paint::paint(None, &frame.screen, usize::from(frame.size.cols)),
            ended: false,
        };
        // A new channel has room for its first chunk.
        chunks
            .try_send(paint)
            .map_err(|_| "the paint could not be queued".to_owned())?;
        let size = frame.size;
        tokio::spawn(follow(reader, frame, text, chunks));
        Ok(Opened {
            output,
            size: Some(size),
        })
    }

    async fn wheel(&mut self, lines: i32) {
        self.screens.scroll(lines).await;
    }
}

/// What an attach last painted, fitted to the size it paints for.
struct Frame {
    screen: ansi::Screen,
    size: TermSize,
    /// The terminal is held at `size`; otherwise `size` is the screen's
    /// own extent, which a larger screen outgrows.
    held: bool,
}

impl Frame {
    /// The screen `text` at the held size, or else at its own extent.
    fn new(held: Option<TermSize>, text: &str) -> Self {
        let mut screen = ansi::parse(text);
        let size = held.unwrap_or_else(|| extent(&screen));
        fit(&mut screen, size);
        Self {
            screen,
            size,
            held: held.is_some(),
        }
    }

    /// The bytes that turn this frame into `text`, which it then holds;
    /// `None` when an unheld screen outgrew the size it was painted for.
    fn next(&mut self, text: &str) -> Option<Vec<u8>> {
        let mut next = ansi::parse(text);
        // Compared within the bounds, so a screen past them stays attached
        // and is clipped like a held one.
        let extent = extent(&next);
        let outgrown = extent.cols > self.size.cols || extent.rows > self.size.rows;
        if outgrown && !self.held {
            return None;
        }
        fit(&mut next, self.size);
        let bytes = vt_paint::paint(Some(&self.screen), &next, usize::from(self.size.cols));
        self.screen = next;
        Some(bytes)
    }
}

/// `screen` as `size` shows it: exactly its rows, and its width the
/// viewer's, which [`vt_paint::paint`] clips each row to. Without that a
/// longer line would change the screen's widest and repaint it whole.
fn fit(screen: &mut ansi::Screen, size: TermSize) {
    screen.lines.resize_with(usize::from(size.rows), Vec::new);
    screen.columns = usize::from(size.cols);
}

/// The cells `screen` takes, display width rather than characters (a CJK
/// character takes two columns), within the sizes a phone may be held at.
fn extent(screen: &ansi::Screen) -> TermSize {
    let width = screen
        .lines
        .iter()
        .map(|line| {
            line.iter()
                .flat_map(|(_, text)| text.chars())
                .map(|c| c.width().unwrap_or(0))
                .sum::<usize>()
        })
        .max()
        .unwrap_or(0);
    TermSize {
        cols: clamp(width, TermSize::COLS),
        rows: clamp(screen.lines.len(), TermSize::ROWS),
    }
}

fn clamp(value: usize, range: std::ops::RangeInclusive<u16>) -> u16 {
    u16::try_from(value)
        .unwrap_or(u16::MAX)
        .clamp(*range.start(), *range.end())
}

/// Reads the screen whenever it is due, and sends what changed, until the
/// follower lets the attach go. The attach ends, for a fresh one, when the
/// pane left, an unheld screen outgrew its size, or reads keep failing.
async fn follow<R: Reader>(
    mut reader: R,
    mut frame: Frame,
    mut last: String,
    chunks: mpsc::Sender<Output>,
) {
    let mut failures = 0;
    let ended = Output {
        bytes: Vec::new(),
        ended: true,
    };
    loop {
        tokio::select! {
            () = reader.wait() => {}
            () = chunks.closed() => return,
        }
        if !reader.present() {
            let _ = chunks.send(ended).await;
            return;
        }
        let text = match reader.read().await {
            Ok(text) => {
                failures = 0;
                text
            }
            Err(error) => {
                failures += 1;
                tracing::warn!(
                    error,
                    failures,
                    "a terminal followed as bytes could not be read"
                );
                if failures >= SCREEN_FAILURES {
                    let _ = chunks.send(ended).await;
                    return;
                }
                continue;
            }
        };
        if text == last {
            continue;
        }
        let Some(bytes) = frame.next(&text) else {
            tracing::debug!("a terminal outgrew its paint; it is painted afresh");
            let _ = chunks.send(ended).await;
            return;
        };
        last = text;
        if !bytes.is_empty()
            && chunks
                .send(Output {
                    bytes,
                    ended: false,
                })
                .await
                .is_err()
        {
            return;
        }
    }
}

/// A Herdr 1 pane, read through Herdr's API and held at the phone's size
/// through a direct attach, as a `term_screen` view holds it.
pub(super) struct HubScreens {
    pub(super) state: Shared,
    pub(super) pane: String,
    /// Dropped with the view, which lets Herdr size the terminal back.
    /// Shared with the readers, which make the hold again when another
    /// client took the terminal, as a `term_screen` view does each read.
    sizing: Arc<Mutex<term_size::Sizing>>,
}

impl HubScreens {
    pub(super) fn new(state: Shared, pane: String) -> Self {
        Self {
            state,
            pane,
            sizing: Arc::default(),
        }
    }
}

impl Screens for HubScreens {
    type Reader = HubReader;

    fn present(&self) -> bool {
        self.state.hub.layout().terminal(&self.pane).is_some()
    }

    async fn hold(&mut self, size: Option<TermSize>) {
        let mut sizing = self.sizing.lock().await;
        sizing.apply(&self.state, &self.pane, size).await;
    }

    async fn scroll(&mut self, lines: i32) {
        // Herdr 1 scrolls the terminal itself, through the attach holding
        // it; the scrolled screen is read at once, as after typing.
        let scrolled = self
            .sizing
            .lock()
            .await
            .scroll(&self.state, &self.pane, lines)
            .await;
        if scrolled {
            self.state.typed.typed(&self.pane);
        } else {
            tracing::debug!(
                pane = self.pane,
                "a terminal followed as bytes cannot scroll"
            );
        }
    }

    fn reader(&self) -> HubReader {
        HubReader {
            state: self.state.clone(),
            pane: self.pane.clone(),
            pace: self.state.typed.pace(&self.pane),
            sizing: self.sizing.clone(),
        }
    }
}

pub(super) struct HubReader {
    state: Shared,
    pane: String,
    pace: Pace,
    sizing: Arc<Mutex<term_size::Sizing>>,
}

impl Reader for HubReader {
    fn present(&self) -> bool {
        self.state.hub.layout().terminal(&self.pane).is_some()
    }

    async fn read(&mut self) -> Result<String, String> {
        // At the size the view holds now, which only the follower changes.
        self.sizing.lock().await.keep(&self.state, &self.pane).await;
        read_scrolled(&self.state, &self.pane, 0, None)
            .await
            .map(|read| read.text)
            .map_err(|error| error.to_string())
    }

    async fn wait(&mut self) {
        self.pace.wait().await;
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests;
