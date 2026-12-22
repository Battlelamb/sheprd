//! A Herdr 1 pane followed as bytes, against a mock Herdr: held at the
//! phone's size, painted with `reset` and that size, and let go on detach.

use super::term_size::attached::{received, with_herdr};
use super::*;
use sheprd_client::protocol::ClientMessage as Wire;

#[tokio::test]
async fn a_herdr_1_pane_streams_its_screen_as_bytes_at_the_phones_size() {
    let dir = tempfile::tempdir().unwrap();
    let (state, mut herdr) = with_herdr(dir.path(), false);
    let mut session = Session::start(state);
    session
        .send(ClientMessage::TermAttach {
            pane: "p2".into(),
            columns: 46,
            rows: 30,
        })
        .await;
    let (first, hello) = received(&mut herdr).await;
    assert!(
        matches!(
            hello,
            Wire::TerminalHello {
                cols: 46,
                rows: 30,
                ..
            }
        ),
        "{hello:?}"
    );
    assert!(matches!(
        received(&mut herdr).await.1,
        Wire::AttachTerminal { .. }
    ));
    let paint = loop {
        if let ServerMessage::TermBytes {
            pane,
            seq,
            reset,
            data,
            columns,
            rows,
        } = session.next().await
        {
            assert_eq!(pane, "p2");
            assert!(reset, "the first paint resets");
            assert_eq!((columns, rows), (Some(46), Some(30)));
            assert_eq!(seq, u64::try_from(data.len()).unwrap());
            break data;
        }
    };
    let mut emulator =
        sheprd_terminal::Emulator::new(sheprd_terminal::Size::new(46, 30).unwrap(), 0);
    emulator.feed(&paint);
    let frame = emulator.frame();
    let top: String = frame.cells[..46]
        .iter()
        .map(|cell| cell.symbol.as_str())
        .collect();
    assert_eq!(top.trim_end(), "$ ls", "the mock's screen");

    session
        .send(ClientMessage::TermDetach { pane: "p2".into() })
        .await;
    assert_eq!(received(&mut herdr).await, (first, Wire::Detach));
}

#[tokio::test]
async fn a_pane_whose_screen_cannot_be_read_is_unsupported() {
    // No terminal of Sheprd's tmux server, and a chat, which has no screen.
    for pane in ["tmux:%1", "sheprd:chat:t1"] {
        let dir = tempfile::tempdir().unwrap();
        let mut layout = layout(EndpointId::random());
        layout.workspaces[0].terminals[0].panes[0].pane = pane.into();
        let mut session = Session::start(offline(dir.path(), layout));
        session
            .send(ClientMessage::TermAttach {
                pane: pane.into(),
                columns: 46,
                rows: 30,
            })
            .await;
        assert_eq!(
            session.next().await,
            ServerMessage::TermUnsupported { pane: pane.into() }
        );
    }
}
