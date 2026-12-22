//! A tmux pane followed as bytes, against a stand-in for the tmux command:
//! painted with `reset`, silent while unchanged, scrolled through tmux's
//! history as a `term_screen` view is, and live again once the phone types.

use super::*;
use sheprd_terminal::{Emulator, Size};
use sheprd_tmux::{CommandHost, CommandTask, Error, Tmux};
use std::sync::{Arc, Mutex};

pub(in crate::native) const PANE: &str = "tmux:tmux-00000000-0000-4000-8000-000000000001";
const COLS: u16 = 46;
const ROWS: u16 = 5;

/// A pane's lines, its history first; the last [`ROWS`] are its screen.
#[derive(Clone)]
pub(in crate::native) struct FakeTmux(Arc<Mutex<Vec<String>>>);

impl CommandHost for FakeTmux {
    fn with_command(
        &self,
        script: &str,
        _persistent: bool,
        run: CommandTask<'_>,
    ) -> Result<(), Error> {
        let script = script.replace('\'', "");
        let lines = self.0.lock().unwrap().clone();
        let history = lines.len() - usize::from(ROWS);
        let answer = if script.contains("capture-pane") {
            let up = script
                .split_once("-S -")
                .and_then(|(_, rest)| rest.split(' ').next()?.parse().ok())
                .unwrap_or(0);
            let shown = lines[history.saturating_sub(up)..].join("\n");
            format!("{history} {ROWS}\n{shown}\n")
        } else if script.contains("#{history_size}") {
            format!("{history}\n")
        } else {
            // No attach: the view follows at the size the pane has.
            return Err(Error::MissingPane);
        };
        let mut command = sheprd_client::new_command("printf");
        command.args(["%s", &answer]);
        run(command.into())
    }
}

/// A phone's emulator, fed what the session sends.
struct Phone {
    session: Session,
    emulator: Emulator,
    seq: u64,
}

impl Phone {
    /// The next bytes, applied; whether they were a fresh paint.
    async fn next(&mut self) -> bool {
        match self.session.next().await {
            ServerMessage::TermBytes {
                pane,
                seq,
                reset,
                data,
                columns,
                rows,
            } => {
                assert_eq!(pane, PANE);
                self.seq += u64::try_from(data.len()).unwrap();
                assert_eq!(seq, self.seq, "every byte is counted");
                let size = reset.then_some((COLS, ROWS));
                assert_eq!(columns.zip(rows), size);
                self.emulator.feed(&data);
                reset
            }
            other => panic!("not bytes: {other:?}"),
        }
    }

    fn rows(&self) -> Vec<String> {
        let frame = self.emulator.frame();
        let mut rows = Vec::new();
        for cells in frame.cells.chunks(usize::from(COLS)) {
            let shown = cells.iter().filter(|cell| !cell.skip);
            let text: String = shown.map(|cell| cell.symbol.as_str()).collect();
            rows.push(text.trim_end().to_owned());
        }
        rows
    }

    async fn quiet(&mut self) {
        let waited =
            tokio::time::timeout(Duration::from_millis(700), self.session.from_live.recv()).await;
        assert!(waited.is_err(), "unexpected {waited:?}");
    }

    async fn scroll(&self, lines: i32) {
        let pane = PANE.into();
        self.session
            .send(ClientMessage::TermScroll { pane, lines })
            .await;
    }
}

pub(in crate::native) fn lines(range: std::ops::RangeInclusive<u32>) -> Vec<String> {
    range.map(|line| format!("行 {line}")).collect()
}

/// A state whose terminal [`PANE`] shows twenty [`lines`], most of them
/// history.
pub(in crate::native) fn with_tmux(dir: &std::path::Path) -> (Shared, FakeTmux) {
    let mut layout = layout(EndpointId::random());
    layout.workspaces[0].terminals[0].panes[0].pane = PANE.into();
    let tmux = FakeTmux(Arc::new(Mutex::new(lines(1..=20))));
    let hub = Hub::offline_with_tmux(layout, Tmux::new(0).on_host(tmux.clone()));
    (crate::web::tests::state_with(dir, hub), tmux)
}

#[tokio::test]
async fn a_tmux_pane_streams_its_screen_and_scrolls_its_history() {
    let dir = tempfile::tempdir().unwrap();
    let (state, tmux) = with_tmux(dir.path());
    let mut phone = Phone {
        session: Session::start(state),
        emulator: Emulator::new(Size::new(COLS, ROWS).unwrap(), 0),
        seq: 0,
    };
    phone
        .session
        .send(ClientMessage::TermAttach {
            pane: PANE.into(),
            columns: COLS,
            rows: ROWS,
        })
        .await;
    assert!(phone.next().await, "the first paint resets");
    assert_eq!(phone.rows(), lines(16..=20));
    phone.quiet().await;

    tmux.0.lock().unwrap().push("行 21".into());
    assert!(!phone.next().await, "a change is a diff");
    assert_eq!(phone.rows(), lines(17..=21));

    // Up into the history, where new output leaves the view on its lines.
    phone.scroll(4).await;
    assert!(!phone.next().await);
    assert_eq!(phone.rows(), lines(13..=17));
    tmux.0.lock().unwrap().push("行 22".into());
    phone.quiet().await;
    phone.scroll(-2).await;
    phone.next().await;
    assert_eq!(phone.rows(), lines(15..=19));

    // Another phone's typing leaves this one where it is; its own shows the
    // live screen.
    let typed = &phone.session.state.typed;
    typed.typed_by(PANE, &DeviceId("another".into()));
    phone.quiet().await;
    let session = &phone.session;
    session.state.typed.typed_by(PANE, &session.device);
    phone.next().await;
    assert_eq!(phone.rows(), lines(18..=22));
}
