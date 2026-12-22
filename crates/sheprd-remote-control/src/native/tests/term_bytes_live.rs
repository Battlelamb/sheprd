//! Opt-in: a real tmux pane and a real Sheprd terminal followed as bytes.
//! Each runs in a private sandbox and touches no server of the user's:
//!
//! ```sh
//! HERDR_TEST_BINARY=/absolute/path/to/tmux cargo test -p sheprd-remote-control \
//!     a_real_tmux_pane_streams_as_bytes -- --ignored
//! HERDR_TEST_TMPDIR=/tmp HERDR_TEST_BINARY=/absolute/path/to/sheprd-acp \
//!     cargo test -p sheprd-remote-control a_real_sheprd_terminal_streams_as_bytes -- --ignored
//! ```

use super::*;
use crate::hub::ApiMethod;
use serde_json::json;
use sheprd_backend::{Backend, Role, Spawn, Terminal};
use sheprd_terminal::{Emulator, Size};
use sheprd_tmux::{CommandHost, CommandTask, Error, Tmux};
use std::{
    path::PathBuf,
    process::Command,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Instant,
};

#[allow(clippy::disallowed_methods, dead_code)]
#[path = "../../../../test-support/sandbox.rs"]
mod sandbox;

/// Prints forty lines, then answers each line typed, in color.
const PROGRAM: &str = r#"row=0
while [ "$row" -lt 40 ]; do printf 'row-%s\n' "$row"; row=$((row + 1)); done
printf 'ready\n'
while read -r line; do printf '\033[1;32mreply\033[0m=%s\n' "$line"; done"#;

fn argv() -> Vec<String> {
    ["/bin/sh", "-c", PROGRAM].map(str::to_owned).to_vec()
}

struct Phone {
    session: Session,
    pane: String,
    emulator: Emulator,
    seq: u64,
}

impl Phone {
    fn text(&self) -> String {
        let frame = self.emulator.frame();
        let mut text = String::new();
        for row in frame.cells.chunks(usize::from(frame.width)) {
            text.extend(
                row.iter()
                    .filter(|cell| !cell.skip)
                    .map(|cell| cell.symbol.as_str()),
            );
            text.truncate(text.trim_end().len());
            text.push('\n');
        }
        text
    }

    async fn attach(&mut self, columns: u16, rows: u16) {
        let pane = self.pane.clone();
        self.session
            .send(ClientMessage::TermAttach {
                pane,
                columns,
                rows,
            })
            .await;
        // Changes queued before the new size come first.
        while self.next().await != Some((columns, rows)) {}
    }

    /// Applies and acknowledges the next bytes; a paint answers its size.
    async fn next(&mut self) -> Option<(u16, u16)> {
        let ServerMessage::TermBytes {
            seq,
            reset,
            data,
            columns,
            rows,
            ..
        } = self.session.next().await
        else {
            panic!("not bytes");
        };
        self.seq += u64::try_from(data.len()).unwrap();
        assert_eq!(seq, self.seq);
        let size = columns.zip(rows);
        assert_eq!(size.is_some(), reset);
        if let Some((columns, rows)) = size {
            self.emulator = Emulator::new(Size::new(columns, rows).unwrap(), 0);
        }
        self.emulator.feed(&data);
        let pane = self.pane.clone();
        self.session
            .send(ClientMessage::TermAck { pane, seq })
            .await;
        size
    }

    async fn until(&mut self, what: &str, shown: impl Fn(&str) -> bool) {
        while !shown(&self.text()) {
            let waited = tokio::time::timeout(Duration::from_secs(5), self.next()).await;
            assert!(waited.is_ok(), "never showed {what}:\n{}", self.text());
        }
    }

    /// Whatever is still arriving, then nothing for a while.
    async fn settle(&mut self) {
        for _ in 0..20 {
            let waited = tokio::time::timeout(Duration::from_millis(900), self.next()).await;
            if waited.is_err() {
                return;
            }
        }
        panic!("an unchanged screen kept sending");
    }

    /// Types `line` as the phone's request does.
    async fn type_line(&self, line: &str) {
        let hub = &self.session.state.hub;
        let text = json!({"pane_id": self.pane, "text": line});
        hub.call(ApiMethod::PaneSendText, text).await.unwrap();
        let keys = json!({"pane_id": self.pane, "keys": ["enter"]});
        hub.call(ApiMethod::PaneSendKeys, keys).await.unwrap();
        let typed = &self.session.state.typed;
        typed.typed_by(&self.pane, &self.session.device);
    }

    async fn scroll(&self, lines: i32) {
        let pane = self.pane.clone();
        self.session
            .send(ClientMessage::TermScroll { pane, lines })
            .await;
    }
}

/// `size` answers `wanted` within a few seconds.
async fn sized(size: &impl Fn() -> (u16, u16), wanted: (u16, u16)) {
    let deadline = Instant::now() + Duration::from_secs(5);
    while size() != wanted {
        assert!(Instant::now() < deadline, "{:?}, not {wanted:?}", size());
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

/// Follows `pane` of `hub` as a phone does, `size` telling the terminal's
/// size, and gives it back at `before`.
async fn exercise(hub: Arc<Hub>, pane: String, size: impl Fn() -> (u16, u16), before: (u16, u16)) {
    let dir = tempfile::tempdir().unwrap();
    let mut phone = Phone {
        session: Session::start(crate::web::tests::state_with(dir.path(), hub)),
        pane,
        emulator: Emulator::new(Size::new(46, 12).unwrap(), 0),
        seq: 0,
    };
    sized(&size, before).await;
    phone.attach(46, 12).await;
    phone.until("ready", |text| text.contains("ready")).await;
    sized(&size, (46, 12)).await;
    phone.settle().await;

    phone.type_line("漢字 wide").await;
    phone
        .until("the reply", |text| text.contains("reply=漢字 wide\n"))
        .await;
    phone.settle().await;

    let live = phone.text();
    phone.scroll(15).await;
    phone
        .until("history", |text| {
            !text.contains("ready") && text.contains("row-2")
        })
        .await;
    phone.type_line("back").await;
    phone
        .until("the live screen", |text| text.contains("reply=back\n"))
        .await;
    assert_ne!(phone.text(), live);

    phone.attach(60, 20).await;
    sized(&size, (60, 20)).await;
    phone
        .until("the screen again", |text| text.contains("reply=back\n"))
        .await;

    let pane = phone.pane.clone();
    phone.session.send(ClientMessage::TermDetach { pane }).await;
    sized(&size, before).await;
}

/// A layout whose one terminal is `pane`.
fn showing(pane: &str) -> Layout {
    let mut layout = layout(EndpointId::random());
    layout.workspaces[0].terminals[0].panes[0].pane = pane.into();
    layout
}

/// The selected tmux on a socket of its own name, in a private directory.
#[derive(Clone)]
struct PrivateTmux {
    dir: PathBuf,
    program: PathBuf,
    socket: String,
}

impl PrivateTmux {
    fn sh(&self, script: &str) -> Command {
        let mut command = sheprd_client::new_command("/bin/sh");
        command
            .env_clear()
            .env("HOME", &self.dir)
            .env("LC_ALL", "en_US.UTF-8")
            .env("PATH", "/usr/bin:/bin")
            .env("SHELL", "/bin/sh")
            .env("TERM", "xterm-256color")
            .env("TMUX_TMPDIR", &self.dir)
            .args(["-c", script]);
        command
    }

    fn tmux(&self, rest: &str) -> Command {
        let program = self.program.display();
        self.sh(&format!("exec '{program}' -L {} {rest}", self.socket))
    }
}

impl CommandHost for PrivateTmux {
    fn with_command(
        &self,
        script: &str,
        _persistent: bool,
        run: CommandTask<'_>,
    ) -> Result<(), Error> {
        let (_, rest) = script
            .split_once("exec tmux '-u' '-L' 'sheprd' ")
            .expect("a command for Sheprd's socket");
        run(self.tmux(&format!("-u {rest}")).into())
    }
}

/// Stops only the server on the private socket.
struct StopServer(PrivateTmux);

impl Drop for StopServer {
    fn drop(&mut self) {
        let _ = self.0.tmux("kill-server").status();
    }
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "requires an explicitly selected tmux executable"]
async fn a_real_tmux_pane_streams_as_bytes() {
    let sandbox = sandbox::Sandbox::new();
    let host = PrivateTmux {
        dir: sandbox.dir.clone(),
        program: sandbox::daemon_binary(),
        socket: format!("sheprd-test-{}", uuid::Uuid::new_v4()),
    };
    let _stop = StopServer(host.clone());
    let tmux = Tmux::new(1000).on_host(host.clone());
    let info = tmux
        .spawn(&Spawn {
            argv: argv(),
            cwd: Some(sandbox.dir.clone()),
            ..Spawn::default()
        })
        .unwrap();
    // The desktop, whose size the pane has before and after the phone.
    let size = Size::new(100, 30).unwrap();
    let mut desktop = tmux.attach(&info.id, size, Role::Active).unwrap();
    desktop.resize(size).unwrap();
    let done = Arc::new(AtomicBool::new(false));
    let stop = done.clone();
    let desktop = std::thread::spawn(move || {
        while !stop.load(Ordering::SeqCst) {
            let _ = desktop.next(Duration::from_millis(50));
        }
    });
    let pane_size = || {
        let id = &info.id;
        let output = host
            .tmux(&format!(
                "display-message -p -t '={id}:' '#{{pane_width}} #{{pane_height}}'"
            ))
            .output()
            .unwrap();
        let text = String::from_utf8(output.stdout).unwrap();
        let (cols, rows) = text.trim().split_once(' ').unwrap();
        (cols.parse().unwrap(), rows.parse().unwrap())
    };
    let pane = format!("tmux:{}", info.id);
    let hub = Hub::offline_with_tmux(showing(&pane), tmux.clone());
    exercise(hub, pane, pane_size, (100, 30)).await;
    done.store(true, Ordering::SeqCst);
    desktop.join().unwrap();
}

/// The daemon the test started: its terminal ends, then it stops, then the
/// child is reaped.
struct StopDaemon {
    binary: PathBuf,
    child: std::process::Child,
}

impl Drop for StopDaemon {
    fn drop(&mut self) {
        // Run in the sandbox's environment, so it finds only its daemon.
        let _ = sheprd_client::new_command(&self.binary)
            .args(["daemon", "stop"])
            .status();
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "requires an explicitly selected sheprd-acp executable"]
async fn a_real_sheprd_terminal_streams_as_bytes() {
    use sheprd_daemon::client::{ConnectOptions, DaemonClient, SpawnTerminalRequest};
    let binary = sandbox::daemon_binary();
    // The daemon is found through the environment, so the test runs itself
    // again in the sandbox's.
    if std::env::var_os("SHEPRD_BYTES_TEST_CHILD").is_none() {
        let sandbox = sandbox::Sandbox::new();
        let status = sandbox
            .command(std::env::current_exe().unwrap(), "test.log")
            .args([
                "--ignored",
                "--exact",
                "native::tests::term_bytes_live::a_real_sheprd_terminal_streams_as_bytes",
                "--nocapture",
            ])
            .env("HERDR_TEST_BINARY", binary)
            .env("SHEPRD_BYTES_TEST_CHILD", "1")
            .status()
            .unwrap();
        let log = std::fs::read_to_string(sandbox.dir.join("test.log")).unwrap();
        assert!(status.success(), "{log}");
        assert!(log.contains("1 passed"), "{log}");
        return;
    }
    let child = sheprd_client::new_command(&binary)
        .args(["daemon", "serve", "--no-auto-continue"])
        .spawn()
        .unwrap();
    let _stop = StopDaemon { binary, child };
    let deadline = Instant::now() + Duration::from_secs(10);
    let client = loop {
        let options = ConnectOptions {
            auto_start: false,
            ..ConnectOptions::default()
        };
        match DaemonClient::connect_default(options) {
            Ok(client) => break client,
            Err(error) => assert!(Instant::now() < deadline, "{error}"),
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    };
    let terminal = client
        .spawn_terminal(SpawnTerminalRequest {
            workspace_id: None,
            cwd: std::env::var("HOME").unwrap(),
            argv: argv(),
            env: Vec::new(),
            cols: 100,
            rows: 30,
            boot_policy: Default::default(),
            label: None,
            labels: Default::default(),
        })
        .unwrap();
    let size = || {
        let state = client.list_state().unwrap();
        let mut terminals = state.terminals.iter();
        let found = terminals.find(|found| found.id == terminal.id).unwrap();
        (found.cols, found.rows)
    };
    let pane = format!("sheprd:{}", terminal.id);
    let hub = Hub::offline(showing(&pane));
    exercise(hub, pane, size, (100, 30)).await;
    client.kill_terminal(&terminal.id).unwrap();
}
