//! A pane read as screens and followed as bytes: its first paint resets at the held
//! size, a change goes out as a diff, an unchanged screen sends nothing, a
//! resize or a phone that fell behind and caught up gets a fresh paint, and
//! the bytes, fed to the emulator herdr-core panes use, draw the screen.

use super::super::{
    super::{SCROLL_QUEUE, ServerMessage, View},
    WINDOW, follow,
};
use super::*;
use sheprd_terminal::{Emulator, Size};
use std::{
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    time::Duration,
};
use tokio::sync::watch;

const PANE: &str = "p2";
const PHONE: TermSize = TermSize { cols: 46, rows: 8 };

/// What the test and the fake pane share.
#[derive(Clone)]
struct Shared {
    present: Arc<AtomicBool>,
    text: Arc<Mutex<Result<String, String>>>,
    /// Bumped to make every reader read once.
    ticks: Arc<watch::Sender<u64>>,
    holds: mpsc::UnboundedSender<Option<TermSize>>,
    scrolls: mpsc::UnboundedSender<i32>,
    /// Readers alive.
    readers: Arc<AtomicUsize>,
}

struct FakeScreens(Shared);

impl Screens for FakeScreens {
    type Reader = FakeReader;

    fn present(&self) -> bool {
        self.0.present.load(Ordering::SeqCst)
    }

    async fn hold(&mut self, size: Option<TermSize>) {
        self.0.holds.send(size).unwrap();
    }

    async fn scroll(&mut self, lines: i32) {
        self.0.scrolls.send(lines).unwrap();
    }

    fn reader(&self) -> FakeReader {
        self.0.readers.fetch_add(1, Ordering::SeqCst);
        FakeReader {
            ticks: self.0.ticks.subscribe(),
            shared: self.0.clone(),
        }
    }
}

struct FakeReader {
    shared: Shared,
    ticks: watch::Receiver<u64>,
}

impl Drop for FakeReader {
    fn drop(&mut self) {
        self.shared.readers.fetch_sub(1, Ordering::SeqCst);
    }
}

impl Reader for FakeReader {
    fn present(&self) -> bool {
        self.shared.present.load(Ordering::SeqCst)
    }

    async fn read(&mut self) -> Result<String, String> {
        self.shared.text.lock().unwrap().clone()
    }

    async fn wait(&mut self) {
        if self.ticks.changed().await.is_err() {
            std::future::pending::<()>().await;
        }
    }
}

struct Harness {
    shared: Shared,
    holds: mpsc::UnboundedReceiver<Option<TermSize>>,
    wheels: mpsc::UnboundedReceiver<i32>,
    size: watch::Sender<Option<TermSize>>,
    acks: watch::Sender<u64>,
    scrolls: mpsc::Sender<i32>,
    from: mpsc::Receiver<ServerMessage>,
    task: tokio::task::JoinHandle<()>,
}

impl Harness {
    fn start(text: &str) -> Self {
        let (holds_tx, holds) = mpsc::unbounded_channel();
        let (wheels_tx, wheels) = mpsc::unbounded_channel();
        let shared = Shared {
            present: Arc::new(AtomicBool::new(true)),
            text: Arc::new(Mutex::new(Ok(text.to_owned()))),
            ticks: Arc::new(watch::channel(0).0),
            holds: holds_tx,
            scrolls: wheels_tx,
            readers: Arc::new(AtomicUsize::new(0)),
        };
        let (size, size_rx) = watch::channel(Some(PHONE));
        let (acks, acks_rx) = watch::channel(0);
        let (scrolls, scrolled) = mpsc::channel(SCROLL_QUEUE);
        let (out, from) = mpsc::channel(64);
        let panes = Painted::new(FakeScreens(shared.clone()));
        let task = tokio::spawn(follow(panes, PANE.into(), size_rx, acks_rx, scrolled, out));
        Self {
            shared,
            holds,
            wheels,
            size,
            acks,
            scrolls,
            from,
            task,
        }
    }

    /// The screen changes to `text` and is read.
    fn show(&self, text: &str) {
        *self.shared.text.lock().unwrap() = Ok(text.to_owned());
        self.tick();
    }

    fn tick(&self) {
        self.shared.ticks.send_modify(|tick| *tick += 1);
    }

    async fn bytes(&mut self) -> (u64, bool, Vec<u8>, Option<TermSize>) {
        match within(self.from.recv()).await.unwrap() {
            ServerMessage::TermBytes {
                pane,
                seq,
                reset,
                data,
                columns,
                rows,
            } => {
                assert_eq!(pane, PANE);
                let size = columns
                    .zip(rows)
                    .map(|(cols, rows)| TermSize { cols, rows });
                (seq, reset, data, size)
            }
            other => panic!("not bytes: {other:?}"),
        }
    }

    async fn quiet(&mut self) {
        let waited = tokio::time::timeout(Duration::from_millis(150), self.from.recv()).await;
        assert!(waited.is_err(), "unexpected {waited:?}");
    }

    /// Live readers, once the count settles at `count`.
    async fn readers(&self, count: usize) {
        within(async {
            while self.shared.readers.load(Ordering::SeqCst) != count {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await;
    }
}

async fn within<T>(future: impl Future<Output = T>) -> T {
    tokio::time::timeout(Duration::from_secs(5), future)
        .await
        .expect("nothing in time")
}

/// A phone's emulator at `size`.
fn phone(size: TermSize) -> Emulator {
    Emulator::new(Size::new(size.cols, size.rows).unwrap(), 0)
}

/// The emulator's rows as text, trailing blanks trimmed.
fn shown(emulator: &Emulator) -> Vec<String> {
    let frame = emulator.frame();
    frame
        .cells
        .chunks(usize::from(frame.width))
        .map(|row| {
            let text: String = row
                .iter()
                .filter(|cell| !cell.skip)
                .map(|cell| cell.symbol.as_str())
                .collect();
            text.trim_end().to_owned()
        })
        .collect()
}

/// `text`'s rows as a phone of `size` shows them.
fn expected(text: &str, size: TermSize) -> Vec<String> {
    let mut rows: Vec<String> = ansi::parse(text)
        .lines
        .iter()
        .map(|line| {
            let row: String = line.iter().map(|(_, run)| run.as_str()).collect();
            row.chars()
                .take(usize::from(size.cols))
                .collect::<String>()
                .trim_end()
                .to_owned()
        })
        .collect();
    rows.resize(usize::from(size.rows), String::new());
    rows
}

const FIRST: &str = "$ ls\n\x1b[1;34msrc\x1b[0m  Cargo.toml\n$ ";
const SECOND: &str = "$ ls\n\x1b[1;34msrc\x1b[0m  Cargo.toml\n$ cargo test";

#[tokio::test]
async fn the_first_paint_resets_at_the_held_size_and_changes_follow_as_diffs() {
    let mut harness = Harness::start(FIRST);
    assert_eq!(within(harness.holds.recv()).await, Some(Some(PHONE)));
    let mut emulator = phone(PHONE);
    let (seq, reset, paint, size) = harness.bytes().await;
    assert!(reset, "the first paint resets");
    assert_eq!(size, Some(PHONE), "and says the size it is for");
    assert_eq!(seq, u64::try_from(paint.len()).unwrap());
    emulator.feed(&paint);
    assert_eq!(shown(&emulator), expected(FIRST, PHONE));

    harness.show(SECOND);
    let (seq_after, reset, diff, size) = harness.bytes().await;
    assert!(!reset && size.is_none(), "a change is a diff");
    assert!(diff.len() < paint.len(), "only what changed: {diff:?}");
    assert!(
        !diff.windows(4).any(|bytes| bytes == b"\x1b[2J"),
        "no clear"
    );
    assert_eq!(seq_after, seq + u64::try_from(diff.len()).unwrap());
    emulator.feed(&diff);
    assert_eq!(shown(&emulator), expected(SECOND, PHONE));

    // Read again unchanged: nothing goes out.
    harness.tick();
    harness.quiet().await;
}

/// Whether a phone's swipe goes to the computer: a wheel turn means
/// something to the program only on the alternate screen.
fn swipes_reach_the_computer(emulator: &Emulator) -> bool {
    use sheprd_backend::{ClientMouseKind, ClientMousePosition, ClientPaneInputEvent};
    let wheel = ClientPaneInputEvent::Mouse {
        kind: ClientMouseKind::ScrollUp,
        position: ClientMousePosition::Cell { column: 1, row: 1 },
        geometry: None,
        modifiers: 0,
        lines: 1,
    };
    !emulator.encode(&wheel).is_empty()
}

#[tokio::test]
async fn screens_are_painted_where_a_swipe_reaches_the_computer() {
    let mut harness = Harness::start(FIRST);
    let mut emulator = phone(PHONE);
    assert!(!swipes_reach_the_computer(&emulator));
    emulator.feed(&harness.bytes().await.2);
    assert!(swipes_reach_the_computer(&emulator));
    harness.show(SECOND);
    emulator.feed(&harness.bytes().await.2);
    assert!(swipes_reach_the_computer(&emulator), "and stay there");
    // A fresh paint does so for a phone that reset its emulator.
    harness
        .size
        .send_replace(Some(TermSize { cols: 60, rows: 12 }));
    let mut emulator = phone(TermSize { cols: 60, rows: 12 });
    emulator.feed(&harness.bytes().await.2);
    assert!(swipes_reach_the_computer(&emulator));
}

#[tokio::test]
async fn wide_characters_survive_a_paint_and_a_change_beside_them() {
    let first = "漢字 👍 ok\n日本語";
    let mut harness = Harness::start(first);
    let mut emulator = phone(PHONE);
    emulator.feed(&harness.bytes().await.2);
    assert_eq!(shown(&emulator), expected(first, PHONE));
    let second = "漢子 👍 no\n日x本語";
    harness.show(second);
    let (_, reset, diff, _) = harness.bytes().await;
    assert!(!reset);
    emulator.feed(&diff);
    assert_eq!(shown(&emulator), expected(second, PHONE));
}

#[tokio::test]
async fn a_new_size_holds_the_terminal_at_it_and_paints_afresh() {
    let mut harness = Harness::start(FIRST);
    harness.bytes().await;
    let wider = TermSize { cols: 60, rows: 12 };
    harness.size.send_replace(Some(wider));
    // The first hold, then the new one.
    within(harness.holds.recv()).await;
    assert_eq!(within(harness.holds.recv()).await, Some(Some(wider)));
    let (_, reset, paint, size) = harness.bytes().await;
    assert!(reset);
    assert_eq!(size, Some(wider));
    let mut emulator = phone(wider);
    emulator.feed(&paint);
    assert_eq!(shown(&emulator), expected(FIRST, wider));
    // The old attach's reader is gone; one reads now.
    harness.readers(1).await;
}

#[tokio::test]
async fn a_screen_wider_or_taller_than_the_phone_is_clipped_to_it() {
    let long = "x".repeat(80);
    let text = format!("{long}\n{}", "row\n".repeat(20));
    let mut harness = Harness::start(&text);
    let (_, _, paint, size) = harness.bytes().await;
    assert_eq!(size, Some(PHONE));
    let mut emulator = phone(PHONE);
    emulator.feed(&paint);
    assert_eq!(shown(&emulator), expected(&text, PHONE));
}

#[tokio::test]
async fn a_phone_that_falls_behind_gets_a_fresh_paint_once_it_catches_up() {
    let mut harness = Harness::start(FIRST);
    let (mut sent, ..) = harness.bytes().await;
    // Whole-screen changes, unacknowledged, until the window is full.
    let screen = |fill: char| format!("{}\n", fill.to_string().repeat(46)).repeat(8);
    let mut fills = ['a', 'b'].into_iter().cycle();
    while sent < WINDOW {
        harness.show(&screen(fills.next().unwrap()));
        sent = harness.bytes().await.0;
    }
    harness.show(&screen(fills.next().unwrap()));
    harness.quiet().await;
    // The attach was let go: no reader while the phone is behind.
    harness.readers(0).await;

    harness.show(FIRST);
    harness.acks.send_replace(sent);
    let (seq, reset, paint, size) = harness.bytes().await;
    assert!(
        reset && size == Some(PHONE),
        "a fresh paint replaces the backlog"
    );
    assert_eq!(
        seq,
        sent + u64::try_from(paint.len()).unwrap(),
        "seq keeps counting"
    );
    let mut emulator = phone(PHONE);
    emulator.feed(&paint);
    assert_eq!(shown(&emulator), expected(FIRST, PHONE));
}

#[tokio::test]
async fn scrolls_scroll_the_terminal() {
    let mut harness = Harness::start(FIRST);
    harness.bytes().await;
    harness.scrolls.send(3).await.unwrap();
    assert_eq!(within(harness.wheels.recv()).await, Some(3));
}

#[tokio::test]
async fn stopping_the_view_ends_its_reader_and_a_pane_gone_reloads() {
    let mut harness = Harness::start(FIRST);
    harness.bytes().await;
    harness.readers(1).await;
    harness.shared.present.store(false, Ordering::SeqCst);
    harness.tick();
    assert_eq!(
        within(harness.from.recv()).await,
        Some(ServerMessage::Reload {
            view: View::Term { pane: PANE.into() }
        })
    );
    within(&mut harness.task).await.unwrap();
    harness.readers(0).await;

    let harness = Harness::start(FIRST);
    harness.readers(1).await;
    harness.task.abort();
    harness.readers(0).await;
}

#[tokio::test]
async fn a_screen_that_cannot_be_read_ends_the_view_with_an_error() {
    let mut harness = Harness::start(FIRST);
    harness.bytes().await;
    *harness.shared.text.lock().unwrap() = Err("gone".into());
    for _ in 0..SCREEN_FAILURES {
        harness.tick();
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    match within(harness.from.recv()).await {
        Some(ServerMessage::Error { message, .. }) => {
            assert!(message.contains("gone"), "{message}")
        }
        other => panic!("unexpected {other:?}"),
    }
}

#[test]
fn an_unheld_screen_paints_at_its_own_extent_until_it_outgrows_it() {
    let mut frame = Frame::new(None, "hello\nworld");
    assert_eq!(
        frame.size,
        TermSize { cols: 20, rows: 5 },
        "clamped up to the smallest"
    );
    assert!(
        frame
            .next("hello\nworld!")
            .is_some_and(|bytes| !bytes.is_empty())
    );
    assert_eq!(frame.next("hello\nworld!"), Some(Vec::new()), "unchanged");
    assert_eq!(frame.next(&"y".repeat(21)), None, "wider than its paint");
    let mut held = Frame::new(Some(PHONE), "hello");
    assert!(
        held.next(&"y".repeat(100)).is_some(),
        "a held one clips instead"
    );
}

#[test]
fn an_unheld_screen_measures_display_columns() {
    // Twenty-two CJK characters take forty-four columns.
    let wide = "漢".repeat(22);
    let mut frame = Frame::new(None, &wide);
    assert_eq!(frame.size.cols, 44);
    let mut emulator = phone(frame.size);
    emulator.feed(&vt_paint::paint(None, &frame.screen, 44));
    assert_eq!(shown(&emulator)[0], wide, "nothing clipped");
    assert_eq!(
        frame.next(&"漢".repeat(23)),
        None,
        "two more columns outgrow it"
    );
}

#[test]
fn an_unheld_screen_past_the_bounds_stays_attached_and_clips() {
    let huge = |fill: &str| format!("{}\n", fill.repeat(500)).repeat(300);
    let mut frame = Frame::new(None, &huge("a"));
    assert_eq!(
        frame.size,
        TermSize {
            cols: 400,
            rows: 200
        }
    );
    let bytes = frame.next(&huge("b")).expect("still attached");
    assert!(!bytes.windows(4).any(|bytes| bytes == b"\x1b[2J"), "a diff");
}

#[cfg(all(unix, feature = "tmux"))]
#[tokio::test]
async fn typing_between_two_attaches_shows_the_live_screen_in_the_next() {
    use crate::native::tests::term_bytes_tmux::{PANE, lines, with_tmux};
    let dir = tempfile::tempdir().unwrap();
    let (state, _tmux) = with_tmux(dir.path());
    let device = DeviceId("phone".into());
    let mut screens = HubScreens::new(state.clone(), device.clone(), PANE.into());
    let live = lines(16..=20).join("\n");
    let history = lines(12..=16).join("\n");
    let mut reader = screens.reader();
    assert_eq!(reader.read().await.unwrap(), live);
    screens.scroll(4).await;
    assert_eq!(reader.read().await.unwrap(), history);

    // The phone falls behind: no reader hears another phone type, then this
    // one.
    drop(reader);
    // However much is typed elsewhere, the view keeps its place.
    for _ in 0..200 {
        state.typed.typed_by(PANE, &DeviceId("another".into()));
        state.typed.typed_by("p9", &device);
    }
    assert_eq!(screens.reader().read().await.unwrap(), history);
    state.typed.typed_by(PANE, &device);
    for _ in 0..200 {
        state.typed.typed("p9");
    }
    assert_eq!(screens.reader().read().await.unwrap(), live);

    // A scroll after typing not heard yet is kept.
    state.typed.typed_by(PANE, &device);
    screens.scroll(4).await;
    assert_eq!(screens.reader().read().await.unwrap(), history);
}
