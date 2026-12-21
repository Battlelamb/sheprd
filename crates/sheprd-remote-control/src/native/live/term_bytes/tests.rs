//! A terminal followed as bytes: its paint goes out as `reset`, live output
//! within the credit window, a fresh paint once a phone that fell behind
//! catches up or the size changes, and detaching lets the attach go.

use super::*;
use serde_json::json;
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

const PHONE: TermSize = TermSize { cols: 46, rows: 30 };

/// A pane whose attaches the test feeds.
struct FakePane {
    present: Arc<AtomicBool>,
    holds: mpsc::UnboundedSender<Option<TermSize>>,
    opens: mpsc::UnboundedSender<mpsc::Sender<Output>>,
    wheels: mpsc::UnboundedSender<i32>,
}

impl Panes for FakePane {
    fn present(&self) -> bool {
        self.present.load(Ordering::SeqCst)
    }

    async fn hold(&mut self, size: Option<TermSize>) {
        self.holds.send(size).unwrap();
    }

    async fn open(&mut self) -> Result<Opened, String> {
        let (output, taken) = mpsc::channel(16);
        self.opens.send(output).unwrap();
        Ok(Opened {
            output: taken,
            size: Some(PHONE),
        })
    }

    async fn wheel(&mut self, lines: i32) {
        self.wheels.send(lines).unwrap();
    }
}

/// A follower and what the test drives it with.
struct Harness {
    present: Arc<AtomicBool>,
    holds: mpsc::UnboundedReceiver<Option<TermSize>>,
    opens: mpsc::UnboundedReceiver<mpsc::Sender<Output>>,
    wheels: mpsc::UnboundedReceiver<i32>,
    size: watch::Sender<Option<TermSize>>,
    acks: watch::Sender<u64>,
    scrolls: mpsc::Sender<i32>,
    from: mpsc::Receiver<ServerMessage>,
    task: tokio::task::JoinHandle<()>,
}

impl Harness {
    fn start() -> Self {
        let present = Arc::new(AtomicBool::new(true));
        let (holds_tx, holds) = mpsc::unbounded_channel();
        let (opens_tx, opens) = mpsc::unbounded_channel();
        let (wheels_tx, wheels) = mpsc::unbounded_channel();
        let pane = FakePane {
            present: present.clone(),
            holds: holds_tx,
            opens: opens_tx,
            wheels: wheels_tx,
        };
        let (size, size_rx) = watch::channel(Some(PHONE));
        let (acks, acks_rx) = watch::channel(0);
        let (scrolls, scrolled) = mpsc::channel(SCROLL_QUEUE);
        let (out, from) = mpsc::channel(64);
        let task = tokio::spawn(follow(
            pane,
            "core:t1".into(),
            size_rx,
            acks_rx,
            scrolled,
            out,
        ));
        Self {
            present,
            holds,
            opens,
            wheels,
            size,
            acks,
            scrolls,
            from,
            task,
        }
    }

    /// The next attach, after the hold it was made at.
    async fn attach(&mut self) -> (Option<TermSize>, mpsc::Sender<Output>) {
        let held = within(self.holds.recv()).await.unwrap();
        (held, within(self.opens.recv()).await.unwrap())
    }

    async fn next(&mut self) -> ServerMessage {
        within(self.from.recv()).await.unwrap()
    }

    /// Nothing more goes out for a moment.
    async fn quiet(&mut self) {
        let waited = tokio::time::timeout(Duration::from_millis(100), self.from.recv()).await;
        assert!(waited.is_err(), "unexpected {waited:?}");
    }
}

async fn within<T>(future: impl Future<Output = T>) -> T {
    tokio::time::timeout(Duration::from_secs(5), future)
        .await
        .expect("nothing in time")
}

async fn feed(attach: &mpsc::Sender<Output>, bytes: &[u8]) {
    let output = Output {
        bytes: bytes.to_vec(),
        ended: false,
    };
    attach.send(output).await.unwrap();
}

fn bytes(seq: u64, reset: bool, data: &[u8], size: Option<TermSize>) -> ServerMessage {
    ServerMessage::TermBytes {
        pane: "core:t1".into(),
        seq,
        reset,
        data: data.to_vec(),
        columns: size.map(|size| size.cols),
        rows: size.map(|size| size.rows),
    }
}

#[test]
fn credit_opens_until_the_window_is_unacknowledged() {
    let mut credit = Credit::default();
    assert!(credit.open());
    assert_eq!(credit.send(100), 100);
    assert_eq!(credit.send(usize::try_from(WINDOW).unwrap() - 100), WINDOW);
    assert!(!credit.open());
    credit.ack(WINDOW + 1);
    assert_eq!(
        credit.unacked(),
        WINDOW,
        "an ack past what was sent is ignored"
    );
    credit.ack(100);
    assert!(credit.open());
    credit.ack(50);
    assert_eq!(
        credit.unacked(),
        WINDOW - 100,
        "an older ack changes nothing"
    );
    credit.behind = true;
    assert!(!credit.open() && !credit.caught_up());
    credit.ack(WINDOW);
    assert!(credit.caught_up());
}

#[tokio::test]
async fn the_first_paint_resets_then_output_follows_with_counted_seq() {
    let mut harness = Harness::start();
    let (held, attach) = harness.attach().await;
    assert_eq!(
        held,
        Some(PHONE),
        "held at the phone's size before attaching"
    );
    feed(&attach, b"\x1b[2Jpaint").await;
    assert_eq!(
        harness.next().await,
        bytes(9, true, b"\x1b[2Jpaint", Some(PHONE))
    );
    feed(&attach, b"more").await;
    assert_eq!(harness.next().await, bytes(13, false, b"more", None));
}

#[tokio::test]
async fn a_large_chunk_is_split_into_messages() {
    let mut harness = Harness::start();
    let (_, attach) = harness.attach().await;
    feed(&attach, b"p").await;
    harness.next().await;
    feed(&attach, &vec![b'x'; MAX_MESSAGE + 5]).await;
    let ServerMessage::TermBytes { seq, data, .. } = harness.next().await else {
        panic!("not bytes");
    };
    assert_eq!((seq, data.len()), (1 + MAX_MESSAGE as u64, MAX_MESSAGE));
    let ServerMessage::TermBytes { seq, data, .. } = harness.next().await else {
        panic!("not bytes");
    };
    assert_eq!((seq, data.len()), (6 + MAX_MESSAGE as u64, 5));
}

#[tokio::test]
async fn a_phone_that_falls_behind_gets_a_fresh_paint_once_it_catches_up() {
    let mut harness = Harness::start();
    let (_, attach) = harness.attach().await;
    feed(&attach, b"paint").await;
    harness.next().await;
    // Fill the window without acknowledging any of it.
    let chunk = vec![b'y'; MAX_MESSAGE];
    let mut sent = 5;
    while sent < WINDOW {
        feed(&attach, &chunk).await;
        harness.next().await;
        sent += MAX_MESSAGE as u64;
    }
    feed(&attach, b"dropped").await;
    harness.quiet().await;
    // The attach is let go while the phone is behind.
    within(attach.closed()).await;
    assert!(harness.opens.try_recv().is_err(), "no attach while behind");

    // Acknowledging part of it is not catching up.
    harness.acks.send_replace(sent - 1);
    harness.quiet().await;
    assert!(harness.opens.try_recv().is_err());

    harness.acks.send_replace(sent);
    let (held, attach) = harness.attach().await;
    assert_eq!(held, Some(PHONE));
    feed(&attach, b"fresh").await;
    assert_eq!(
        harness.next().await,
        bytes(sent + 5, true, b"fresh", Some(PHONE)),
        "the backlog is replaced by a paint, and seq keeps counting"
    );
}

#[tokio::test]
async fn a_new_size_holds_the_terminal_at_it_and_paints_afresh() {
    let mut harness = Harness::start();
    let (_, attach) = harness.attach().await;
    feed(&attach, b"paint").await;
    harness.next().await;
    let wider = TermSize { cols: 60, rows: 30 };
    harness.size.send_replace(Some(wider));
    let (held, again) = harness.attach().await;
    assert_eq!(held, Some(wider));
    within(attach.closed()).await;
    feed(&again, b"repaint").await;
    assert!(matches!(
        harness.next().await,
        ServerMessage::TermBytes {
            reset: true,
            seq: 12,
            ..
        }
    ));
}

#[tokio::test]
async fn an_ended_attach_reattaches_and_a_pane_gone_reloads() {
    let mut harness = Harness::start();
    let (_, attach) = harness.attach().await;
    feed(&attach, b"paint").await;
    harness.next().await;
    attach
        .send(Output {
            bytes: b"bye".to_vec(),
            ended: true,
        })
        .await
        .unwrap();
    assert_eq!(harness.next().await, bytes(8, false, b"bye", None));
    // Recovered: a new attach paints afresh.
    let (_, again) = harness.attach().await;
    feed(&again, b"back").await;
    assert!(matches!(
        harness.next().await,
        ServerMessage::TermBytes { reset: true, .. }
    ));

    harness.present.store(false, Ordering::SeqCst);
    drop(again);
    assert_eq!(
        harness.next().await,
        ServerMessage::Reload {
            view: View::Term {
                pane: "core:t1".into()
            }
        }
    );
    within(&mut harness.task).await.unwrap();
}

#[tokio::test]
async fn scrolls_turn_the_programs_wheel() {
    let mut harness = Harness::start();
    let _attach = harness.attach().await;
    harness.scrolls.send(3).await.unwrap();
    assert_eq!(within(harness.wheels.recv()).await, Some(3));
}

#[tokio::test]
async fn detaching_stops_the_view_and_lets_the_attach_go() {
    let dir = tempfile::tempdir().unwrap();
    let state = crate::web::tests::state(dir.path());
    let mut harness = Harness::start();
    let (_, attach) = harness.attach().await;
    // The view as `attach` starts it, around the harness's follower.
    let mut views = Views::default();
    let task = std::mem::replace(&mut harness.task, tokio::spawn(async {}));
    views.start(
        View::Term {
            pane: "core:t1".into(),
        },
        false,
        async move {
            let _ = task.await;
        },
    );
    let (acks_tx, mut acks) = watch::channel(0);
    let (scrolls, _scrolled) = mpsc::channel(1);
    // A view's control counts only while its follower holds the size.
    let (size, _sized) = watch::channel(None);
    views.terms.insert(
        "core:t1".into(),
        TermControl {
            size,
            scrolls,
            acks: Some(acks_tx),
        },
    );
    let (out, _from) = mpsc::channel(4);
    let ack = ClientMessage::TermAck {
        pane: "core:t1".into(),
        seq: 9,
    };
    assert_eq!(handle(&state, &mut views, ack, &out), None);
    within(acks.changed()).await.unwrap();
    assert_eq!(*acks.borrow(), 9, "an ack reaches the view");
    // A `term_screen` view's size is not resized by a subscription: it
    // gives way to a new view instead.
    assert!(!views.resize("core:t1", None));

    let detach = ClientMessage::TermDetach {
        pane: "core:t1".into(),
    };
    assert_eq!(handle(&state, &mut views, detach, &out), None);
    assert!(views.terms.is_empty() && views.running.is_empty());
    drop(harness.acks);
    drop(harness.size);
    within(attach.closed()).await;
}

#[test]
fn the_messages_read_and_write_as_the_contract_says() {
    let attach: ClientMessage = serde_json::from_value(
        json!({"type": "term_attach", "pane": "p", "columns": 46, "rows": 30}),
    )
    .unwrap();
    assert_eq!(
        attach,
        ClientMessage::TermAttach {
            pane: "p".into(),
            columns: 46,
            rows: 30
        }
    );
    let ack: ClientMessage =
        serde_json::from_value(json!({"type": "term_ack", "pane": "p", "seq": 12})).unwrap();
    assert_eq!(
        ack,
        ClientMessage::TermAck {
            pane: "p".into(),
            seq: 12
        }
    );
    let detach: ClientMessage =
        serde_json::from_value(json!({"type": "term_detach", "pane": "p"})).unwrap();
    assert_eq!(detach, ClientMessage::TermDetach { pane: "p".into() });

    let paint = serde_json::to_value(bytes(3, true, b"\x1b[m", Some(PHONE))).unwrap();
    assert_eq!(
        paint,
        json!({"type": "term_bytes", "pane": "core:t1", "seq": 3, "reset": true,
            "data": "G1tt", "columns": 46, "rows": 30})
    );
    let live = serde_json::to_value(bytes(4, false, b"a", None)).unwrap();
    assert_eq!(
        live,
        json!({"type": "term_bytes", "pane": "core:t1", "seq": 4, "reset": false, "data": "YQ=="})
    );
    let unsupported = serde_json::to_value(ServerMessage::TermUnsupported { pane: "p".into() });
    assert_eq!(
        unsupported.unwrap(),
        json!({"type": "term_unsupported", "pane": "p"})
    );
}

#[tokio::test]
async fn a_herdr_1_terminal_is_unsupported_and_an_unknown_one_refused() {
    use crate::native::tests::{Session, layout, offline};
    let dir = tempfile::tempdir().unwrap();
    let endpoint = sheprd_chat_protocol::EndpointId::random();
    let mut session = Session::start(offline(dir.path(), layout(endpoint)));
    let attach = |pane: &str| ClientMessage::TermAttach {
        pane: pane.into(),
        columns: 46,
        rows: 30,
    };
    session.send(attach("p2")).await;
    assert_eq!(
        session.next().await,
        ServerMessage::TermUnsupported { pane: "p2".into() }
    );
    session.send(attach("nope")).await;
    assert_eq!(
        session.next().await,
        ServerMessage::Error {
            message: "no such terminal".into(),
            view: Some(View::Term {
                pane: "nope".into()
            }),
        }
    );
}

#[tokio::test]
async fn a_stale_ack_past_what_was_sent_does_not_hide_later_ones() {
    let dir = tempfile::tempdir().unwrap();
    let state = crate::web::tests::state(dir.path());
    let mut views = Views::default();
    views.start(
        View::Term {
            pane: "core:t1".into(),
        },
        false,
        std::future::pending(),
    );
    let (acks_tx, mut acks) = watch::channel(0);
    let (scrolls, _scrolled) = mpsc::channel(1);
    let (size, _sized) = watch::channel(None);
    views.terms.insert(
        "core:t1".into(),
        TermControl {
            size,
            scrolls,
            acks: Some(acks_tx),
        },
    );
    let (out, _from) = mpsc::channel(4);
    let ack = |seq| ClientMessage::TermAck {
        pane: "core:t1".into(),
        seq,
    };
    // An ack from before a reconnect, past anything this view sent.
    assert_eq!(handle(&state, &mut views, ack(1 << 30), &out), None);
    within(acks.changed()).await.unwrap();
    assert_eq!(handle(&state, &mut views, ack(9), &out), None);
    within(acks.changed()).await.unwrap();
    assert_eq!(*acks.borrow(), 9, "the valid ack reaches the view");

    // The follower ignores the stale one and takes the valid one.
    let mut credit = Credit::default();
    credit.send(20);
    credit.ack(1 << 30);
    credit.ack(9);
    assert_eq!(credit.unacked(), 11);
}

#[tokio::test]
async fn a_size_out_of_range_follows_without_an_error() {
    use crate::native::tests::{Session, layout, offline};
    let dir = tempfile::tempdir().unwrap();
    let mut layout = layout(sheprd_chat_protocol::EndpointId::random());
    layout.workspaces[0].terminals[0].panes[0].pane = "core:t1".into();
    let mut session = Session::start(offline(dir.path(), layout));
    session
        .send(ClientMessage::TermAttach {
            pane: "core:t1".into(),
            columns: 0,
            rows: 30,
        })
        .await;
    // The offline hub has no core to attach to: the first thing heard is
    // the follower's, not a refusal of the size, which the phone would
    // take as the end of the stream.
    match session.next().await {
        ServerMessage::Error { message, .. } => {
            assert!(
                message.starts_with("This terminal could not be followed"),
                "{message}"
            );
        }
        other => panic!("unexpected {other:?}"),
    }
}
