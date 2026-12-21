//! The window's links to herdr-core: this computer's, found running or
//! started from the copy bundled beside the app when the window is allowed
//! to, and each other host's, reached over the bridge the app runs to it
//! (`sheprd_client::core_bridge`). Each dials on a thread of its own; the
//! window reads the outcome on its tick.

use super::Error;
use sheprd_client::ConnectTarget;
use sheprd_core_client::{Core, CoreBackend, Endpoint, PROGRAM};
use std::{
    sync::{
        Arc, Mutex, MutexGuard, PoisonError,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};

/// Scrollback lines each herdr-core terminal keeps in the app until the
/// window says what `herdr_2_scrollback` asks for.
const SCROLLBACK: usize = crate::config::HERDR_2_SCROLLBACK;
/// How long a started core has to listen.
const START_TIMEOUT: Duration = Duration::from_secs(20);
/// How long a failed join waits before restored tabs try again, so a core
/// that is not running costs one attempt now and then, not one per tick.
const JOIN_RETRY: Duration = Duration::from_secs(2);
/// [`JOIN_RETRY`] for another host, where each attempt opens an SSH
/// connection and a host that is down takes seconds to say so.
const REMOTE_RETRY: Duration = Duration::from_secs(15);

/// How many times this process restarted its local core (`repair`). A start
/// that found the core stale restarts it only if no other start did since it
/// began, so two windows refused at once restart it once, and the second
/// joins the core the first started instead of interrupting its retry.
static RESTARTS: AtomicU64 = AtomicU64::new(0);

/// Held while this process restarts its local core (`repair`) and
/// by each local join, so a window joining meanwhile reaches the new core
/// instead of finding none in the gap, reading it as missing, and starting
/// another or asking the user to install Herdr.
static RESTART: Mutex<()> = Mutex::new(());

fn restart_lock() -> MutexGuard<'static, ()> {
    RESTART.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Where the window's herdr-core connection stands.
#[derive(Default)]
pub(crate) enum State {
    #[default]
    Idle,
    Connecting(std::sync::mpsc::Receiver<Result<CoreBackend, Error>>),
    Ready(CoreBackend),
    /// Shared so the window can show it without moving it.
    Unavailable(Arc<Error>),
}

/// Whether the window may start a core when none is running.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Start {
    /// Only join a core that already runs.
    Join,
    /// Start the user's `herdr-core`, else the bundled one. The window asks
    /// for this when no Herdr 1 is installed, when the user did, or for a
    /// tab saved with herdr-core panes, whose core a reboot stopped.
    IfMissing,
}

/// How an attempt joins: the real one dials herdr-core; tests stand in.
type Join = Arc<dyn Fn(Start) -> Result<CoreBackend, Error> + Send + Sync>;

pub(crate) struct Hub {
    /// What the attempt in flight may do.
    attempt: Option<Start>,
    /// How many attempts it made, for tests that count dials.
    #[cfg(test)]
    dials: usize,
    /// When the last attempt failed.
    failed: Option<Instant>,
    join: Join,
    /// How long a failed join waits before a join-only ask dials again.
    retry: Duration,
    /// Scrollback lines each terminal attached from now on keeps.
    scrollback: usize,
    state: State,
    /// A start asked for while a join-only attempt was in flight; it runs if
    /// that attempt fails, rather than being dropped.
    wants_start: bool,
}

impl Default for Hub {
    fn default() -> Self {
        Self::with_join(join)
    }
}

impl Hub {
    pub(crate) fn with_join(
        join: impl Fn(Start) -> Result<CoreBackend, Error> + Send + Sync + 'static,
    ) -> Self {
        Self {
            attempt: None,
            #[cfg(test)]
            dials: 0,
            failed: None,
            join: Arc::new(join),
            retry: JOIN_RETRY,
            scrollback: SCROLLBACK,
            state: State::Idle,
            wants_start: false,
        }
    }

    /// The core on `target`, another host, which its bridge starts there
    /// when none is running. A restored tab and a new one dial alike.
    pub(crate) fn remote(target: ConnectTarget) -> Self {
        Self {
            retry: REMOTE_RETRY,
            ..Self::with_join(move |_| join_remote(&target))
        }
    }

    /// A Herdr 1-only host for tests of the daemon's worktree requests.
    #[cfg(test)]
    pub(crate) fn without_core_for_test() -> Self {
        Self {
            state: State::Unavailable(Arc::new(Error::NotBundled)),
            ..Self::with_join(|_| Err(Error::NotBundled))
        }
    }

    /// How many attempts it made, for tests on every platform.
    #[cfg(test)]
    pub(crate) fn dials(&self) -> usize {
        self.dials
    }

    pub(crate) fn state(&self) -> &State {
        &self.state
    }

    /// Sets the scrollback lines of terminals attached from now on, through
    /// this connection and the next; those attached already keep theirs.
    pub(crate) fn set_scrollback(&mut self, lines: usize) {
        if self.scrollback == lines {
            return;
        }
        self.scrollback = lines;
        if let State::Ready(backend) = &mut self.state {
            backend.set_scrollback(lines);
        }
    }

    pub(crate) fn backend(&self) -> Option<&CoreBackend> {
        match &self.state {
            State::Ready(backend) => Some(backend),
            _ => None,
        }
    }

    /// Connects on a background thread unless already connected or trying.
    /// A join-only ask waits a moment after a failure; asking to start
    /// always tries, and upgrades a join-only attempt in flight.
    pub(crate) fn connect(&mut self, start: Start) {
        match &self.state {
            State::Ready(_) => return,
            State::Connecting(_) => {
                self.wants_start |= start == Start::IfMissing && self.attempt == Some(Start::Join);
                return;
            }
            State::Unavailable(_)
                if start == Start::Join
                    && self
                        .failed
                        .is_some_and(|failed| failed.elapsed() < self.retry) =>
            {
                return;
            }
            State::Idle | State::Unavailable(_) => {}
        }
        self.attempt = Some(start);
        #[cfg(test)]
        {
            self.dials += 1;
        }
        let join = Arc::clone(&self.join);
        let (send, receive) = std::sync::mpsc::sync_channel(1);
        let spawned = std::thread::Builder::new()
            .name("herdr-core-connect".into())
            .spawn(move || {
                let _ = send.send(join(start));
            });
        self.state = match spawned {
            Ok(_) => State::Connecting(receive),
            Err(error) => State::Unavailable(Arc::new(Error::Worker(error))),
        };
    }

    /// Connects for a tab saved with this core's panes: starts the core when
    /// none runs, as after a reboot, but after a failure waits the retry
    /// interval as a join does, since restored tabs ask on every tick.
    pub(crate) fn connect_restored(&mut self) {
        if !self.cooling() {
            self.connect(Start::IfMissing);
        }
    }

    /// Whether the last attempt failed within the retry interval, so asking
    /// again now would dial too soon.
    pub(crate) fn cooling(&self) -> bool {
        matches!(self.state, State::Unavailable(_))
            && self
                .failed
                .is_some_and(|failed| failed.elapsed() < self.retry)
    }

    /// Takes `backend`, a link a start made to the core it restarted or found
    /// restarted (`repair`), in place of the link to the old core. An
    /// attempt in flight is left to end unread.
    pub(crate) fn adopt(&mut self, mut backend: CoreBackend) {
        backend.set_scrollback(self.scrollback);
        self.attempt = None;
        self.failed = None;
        self.state = State::Ready(backend);
        self.wants_start = false;
    }

    /// Drops this link and any attempt in flight, and dials as `next` does
    /// from now on. A test's stand-in keeps its own dial, so no test reaches a
    /// real host.
    pub(super) fn redial(&mut self, next: Self) {
        #[cfg(not(test))]
        {
            self.join = next.join;
        }
        self.retry = next.retry;
        self.forget();
    }

    /// Forgets the last attempt and its outcome, so the next ask dials anew,
    /// as for a core just installed. An attempt in flight is left to end
    /// unread.
    pub(crate) fn forget(&mut self) {
        self.attempt = None;
        self.failed = None;
        self.state = State::Idle;
        self.wants_start = false;
    }

    /// Takes the connection's outcome; true when the state changed. A lost
    /// connection reads as idle again, so the next ask reconnects.
    pub(crate) fn poll(&mut self) -> bool {
        match &self.state {
            State::Connecting(outcome) => match outcome.try_recv() {
                Ok(Ok(mut backend)) => {
                    backend.set_scrollback(self.scrollback);
                    self.state = State::Ready(backend);
                }
                Ok(Err(_)) if std::mem::take(&mut self.wants_start) => {
                    self.state = State::Idle;
                    self.connect(Start::IfMissing);
                    return false;
                }
                Ok(Err(error)) => {
                    self.failed = Some(Instant::now());
                    self.state = State::Unavailable(Arc::new(error));
                }
                Err(std::sync::mpsc::TryRecvError::Empty) => return false,
                Err(std::sync::mpsc::TryRecvError::Disconnected) => self.state = State::Idle,
            },
            State::Ready(backend) if backend.core().is_lost() => self.state = State::Idle,
            _ => return false,
        }
        true
    }
}

/// Blocking: joins the session's core, starting one first when allowed.
fn join(start: Start) -> Result<CoreBackend, Error> {
    let _restart = restart_lock();
    let endpoint = Endpoint::resolve(sheprd_client::login_env::var)?;
    let first = match Core::connect(&endpoint) {
        Ok(core) => return Ok(CoreBackend::new(core, SCROLLBACK)),
        Err(error) => error,
    };
    // The App Store build only joins: a core it started would inherit its
    // sandbox, and with it every shell and agent in its terminals.
    // Nor does the demo, whose core is made up.
    if start == Start::Join
        || cfg!(feature = "mas")
        || crate::demo::active()
        || !matches!(first, sheprd_core_client::Error::Connect { .. })
    {
        return Err(first.into());
    }
    let binary = crate::bundled::locate(PROGRAM).ok_or(Error::NotBundled)?;
    sheprd_core_client::start(&binary, sheprd_client::login_env::apply, START_TIMEOUT)?;
    dial_started(&endpoint)
}

/// How many restarts `repair` has made, read when a start begins.
pub(super) fn restarts() -> u64 {
    RESTARTS.load(Ordering::Acquire)
}

/// Blocking: a fresh link to this computer's core for a start that began
/// after `seen` restarts and found the core stale, starting no terminals
/// because its executable was replaced while it ran. The core is restarted
/// from the same `herdr-core` a start would use, unless another start
/// already restarted it since, when this only joins the new one; programs
/// in its terminals keep running.
pub(super) fn repair(seen: u64) -> Result<CoreBackend, Error> {
    let _restart = restart_lock();
    let endpoint = Endpoint::resolve(sheprd_client::login_env::var)?;
    // The demo's core is made up: there is no executable to restart.
    if !crate::demo::active() && restarts_now(seen, RESTARTS.load(Ordering::Acquire)) {
        let binary = crate::bundled::locate(PROGRAM).ok_or(Error::NotBundled)?;
        sheprd_core_client::restart(&binary, sheprd_client::login_env::apply, START_TIMEOUT)?;
        RESTARTS.fetch_add(1, Ordering::Release);
    }
    dial_started(&endpoint)
}

/// Blocking: restarts this computer's `herdr-core` daemon from the binary
/// beside Sheprd (or on `PATH`). Running terminal programs keep running.
pub(crate) fn restart_local() -> Result<(), Error> {
    let _restart = restart_lock();
    let endpoint = Endpoint::resolve(sheprd_client::login_env::var)?;
    let binary = crate::bundled::locate(PROGRAM).ok_or(Error::NotBundled)?;
    sheprd_core_client::restart(&binary, sheprd_client::login_env::apply, START_TIMEOUT)?;
    RESTARTS.fetch_add(1, Ordering::Release);
    dial_started(&endpoint).map(drop)
}

/// Whether `repair` restarts the core: only when no restart happened since
/// the start began.
pub(super) fn restarts_now(seen: u64, now: u64) -> bool {
    seen == now
}

/// Joins a core `server start` or `server restart` just reported listening.
fn dial_started(endpoint: &Endpoint) -> Result<CoreBackend, Error> {
    // The command returns once the core listens; a slow file system can
    // still refuse the first dial.
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        match Core::connect(endpoint) {
            Ok(core) => return Ok(CoreBackend::new(core, SCROLLBACK)),
            Err(sheprd_core_client::Error::Connect { .. }) if Instant::now() < deadline => {
                std::thread::sleep(Duration::from_millis(50));
            }
            Err(error) => return Err(error.into()),
        }
    }
}

/// Blocking: reaches the core on another host through the bridge the app
/// runs to it, which starts that host's core when none is running.
fn join_remote(target: &ConnectTarget) -> Result<CoreBackend, Error> {
    // The attempt runs to its end; the bridge's own deadlines bound it.
    let stop = AtomicBool::new(false);
    let bridge = match target {
        ConnectTarget::Ssh { target, .. } => sheprd_client::core_bridge::ssh(target, &stop)?,
        ConnectTarget::Wsl { distro, .. } => sheprd_client::core_bridge::wsl(distro, &stop)?,
        // A demo host's core is served in this process.
        ConnectTarget::Demo { host } => {
            let stream = crate::demo::connect(host)
                .map_err(|error| Error::Bridge(std::io::Error::other(error).into()))?;
            return Ok(CoreBackend::new(Core::over_stream(stream)?, SCROLLBACK));
        }
        #[cfg(feature = "cloud")]
        ConnectTarget::Cloud { .. } => sheprd_remote::cloud::connect_core(target, &stop)
            .map_err(|error| Error::Bridge(error.into()))?,
        ConnectTarget::Local | ConnectTarget::Session { .. } | ConnectTarget::Socket(_) => {
            return Err(Error::NotRemote);
        }
    };
    Ok(CoreBackend::new(Core::bridged(bridge)?, SCROLLBACK))
}

#[cfg(test)]
mod tests;
