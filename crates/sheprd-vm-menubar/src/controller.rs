//! Background controller managing the broker connection (or embedded broker),
//! Streamable HTTP MCP endpoint, bearer token store, human takeover leases,
//! and periodic state polling — completely off the UI thread.

mod machine_ops;
mod worker;

use crate::{
    model::{BrokerSnapshot, MenuAction},
    prefs::LoginItem,
    viewer::HumanLeases,
};
pub(crate) use machine_ops::HUMAN_LEASE_TTL_SECONDS;
use sheprd_machine_broker::{Backend, HostBackend};
use sheprd_machine_broker_client::protocol::History;
use std::{
    net::SocketAddr,
    path::PathBuf,
    sync::{
        Arc, Mutex, MutexGuard, PoisonError,
        atomic::{AtomicBool, AtomicU64, Ordering},
        mpsc::{self, Sender},
    },
    thread::{self, JoinHandle},
};
use worker::{Message, WorkerRuntime, run_worker};

const DEFAULT_HTTP_PORT: u16 = 7475;

/// Startup configuration for [`MenuController`].
#[derive(Clone, Debug)]
pub struct ControllerConfig {
    pub socket_path: PathBuf,
    pub tokens_path: PathBuf,
    pub broker_bin_path: String,
    pub embed_broker_if_offline: bool,
    /// Where agents with a key connect while the person lets them; `None`
    /// never listens.
    pub mcp_http_bind: Option<SocketAddr>,
    /// What opens the app at login, where something can.
    pub login: Option<LoginItem>,
}

impl ControllerConfig {
    pub fn default_http_bind() -> SocketAddr {
        SocketAddr::from(([127, 0, 0, 1], DEFAULT_HTTP_PORT))
    }
}

/// Shared UI state read by the AppKit menu bar thread without blocking.
#[derive(Default)]
struct SharedState {
    snapshot: BrokerSnapshot,
    pending_clipboard: Option<String>,
    quit_requested: bool,
    /// Whether quitting waits for machines to start, stop, or be suspended.
    finishing: bool,
    /// Today's turns and events, read only while a window shows them.
    history: Option<Arc<History>>,
    /// The last tickets that finished, so buttons know when to settle.
    finished: Finished,
    /// What the last finished action had to say.
    feedback: Option<Feedback>,
}

/// Names one dispatched action, to tell when it has finished.
pub type Ticket = u64;

/// Which actions are done. Slow ones finish out of order.
#[derive(Clone, Debug, Default)]
struct Finished {
    /// Every ticket up to this one is done.
    through: Ticket,
    later: std::collections::BTreeSet<Ticket>,
}

impl Finished {
    fn add(&mut self, ticket: Ticket) {
        self.later.insert(ticket);
        while self.later.remove(&(self.through + 1)) {
            self.through += 1;
        }
    }

    fn contains(&self, ticket: Ticket) -> bool {
        ticket <= self.through || self.later.contains(&ticket)
    }
}

/// A sentence for the person about an action of theirs.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Feedback {
    /// Grows with each one, so the same words twice are shown twice.
    pub serial: u64,
    /// The action it is about, so only the window that asked shows it.
    pub ticket: Ticket,
    pub text: String,
    pub failed: bool,
}

fn lock(shared: &Mutex<SharedState>) -> MutexGuard<'_, SharedState> {
    shared.lock().unwrap_or_else(PoisonError::into_inner)
}

fn send(tx: &Sender<Message>, tickets: &AtomicU64, action: MenuAction) -> Ticket {
    let ticket = tickets.fetch_add(1, Ordering::Relaxed) + 1;
    let _ = tx.send(Message::Do { ticket, action });
    ticket
}

/// Handle used by the UI thread to read state and send non-blocking actions.
pub struct MenuController {
    shared: Arc<Mutex<SharedState>>,
    tx: Sender<Message>,
    tickets: AtomicU64,
    /// Whether a window shows history, which is not read otherwise.
    watching_history: Arc<AtomicBool>,
    worker_done: Arc<AtomicBool>,
    worker: Option<JoinHandle<()>>,
    leases: HumanLeases,
    socket_path: PathBuf,
}

impl MenuController {
    /// Spawns the background worker thread and returns immediately.
    pub fn start(config: ControllerConfig) -> Self {
        Self::start_with_backend(config, HostBackend::new)
    }

    /// Like [`Self::start`], with an embedded broker (when one is needed)
    /// over the backends `make_backend` returns instead of this Mac's VMs.
    pub(crate) fn start_with_backend<B: Backend + 'static>(
        config: ControllerConfig,
        make_backend: impl Fn() -> B + Send + 'static,
    ) -> Self {
        let initial_snapshot = BrokerSnapshot {
            socket_display: config.socket_path.display().to_string(),
            broker_bin_path: config.broker_bin_path.clone(),
            ..BrokerSnapshot::default()
        };
        let shared = Arc::new(Mutex::new(SharedState {
            snapshot: initial_snapshot,
            ..SharedState::default()
        }));
        let (tx, rx) = mpsc::channel();
        let leases = HumanLeases::default();
        let worker_leases = leases.clone();
        let socket_path = config.socket_path.clone();
        let worker_done = Arc::new(AtomicBool::new(false));
        let watching_history = Arc::new(AtomicBool::new(false));
        let worker_watching = Arc::clone(&watching_history);
        let results = tx.clone();
        let worker_shared = Arc::clone(&shared);
        let worker_flag = Arc::clone(&worker_done);
        let worker = thread::Builder::new()
            .name("vm-menubar-worker".into())
            .spawn(move || {
                run_worker(
                    WorkerRuntime::new(
                        config,
                        worker_leases,
                        Box::new(make_backend),
                        worker_watching,
                        results,
                    ),
                    &worker_shared,
                    &rx,
                );
                worker_flag.store(true, Ordering::Release);
            })
            .ok();
        if worker.is_none() {
            worker_done.store(true, Ordering::Release);
        }
        Self {
            shared,
            tx,
            tickets: AtomicU64::default(),
            watching_history,
            worker_done,
            worker,
            leases,
            socket_path,
        }
    }

    /// The human leases this menu bar holds, for viewer windows' input.
    pub fn human_leases(&self) -> HumanLeases {
        self.leases.clone()
    }

    /// The broker socket viewer windows connect to (the embedded broker
    /// serves the same path).
    pub fn socket_path(&self) -> &std::path::Path {
        &self.socket_path
    }

    /// Returns true once the background worker has released leases and exited.
    pub fn is_finished(&self) -> bool {
        self.worker_done.load(Ordering::Acquire)
    }

    /// Returns the latest snapshot without performing any I/O.
    pub fn snapshot(&self) -> BrokerSnapshot {
        lock(&self.shared).snapshot.clone()
    }

    /// Takes any text queued for copying to the system pasteboard.
    pub fn take_clipboard(&self) -> Option<String> {
        lock(&self.shared).pending_clipboard.take()
    }

    /// Whether the user requested application exit.
    pub fn quit_requested(&self) -> bool {
        lock(&self.shared).quit_requested
    }

    /// Whether quitting waits for work on machines, which takes longer than
    /// letting go of them.
    pub fn is_finishing(&self) -> bool {
        lock(&self.shared).finishing
    }

    /// Whether the action with this ticket is done, well or not. The snapshot
    /// already shows its effect by then.
    pub fn is_done(&self, ticket: Ticket) -> bool {
        lock(&self.shared).finished.contains(ticket)
    }

    /// What the last finished action had to say, if any said something.
    pub fn feedback(&self) -> Option<Feedback> {
        lock(&self.shared).feedback.clone()
    }

    /// The last day's turns and events, once [`Self::watch_history`] is on.
    pub fn history(&self) -> Option<Arc<History>> {
        lock(&self.shared).history.clone()
    }

    /// Reads history with each refresh while a window shows it.
    pub fn watch_history(&self, watching: bool) {
        if self.watching_history.swap(watching, Ordering::Relaxed) != watching && watching {
            let _ = self.tx.send(Message::Refresh);
        }
    }

    /// Queues an action for background execution (non-blocking).
    pub fn dispatch(&self, action: MenuAction) -> Ticket {
        if action.is_quit() {
            lock(&self.shared).quit_requested = true;
        }
        send(&self.tx, &self.tickets, action)
    }

    /// Stops the background worker and embedded broker cleanly.
    pub fn shutdown(mut self) {
        send(&self.tx, &self.tickets, MenuAction::Quit);
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

impl Drop for MenuController {
    fn drop(&mut self) {
        send(&self.tx, &self.tickets, MenuAction::Quit);
        // Join synchronously only if not already detached by AppKit main-thread
        // teardown (or when the worker has already completed).
        if let Some(worker) = self.worker.take()
            && self.worker_done.load(Ordering::Acquire)
        {
            let _ = worker.join();
        }
    }
}

#[cfg(all(test, unix))]
mod tests;
