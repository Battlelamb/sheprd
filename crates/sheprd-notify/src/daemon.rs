//! `sheprd-notify serve`: lists this computer's herdr-core terminals every
//! second, hears which of the agents the app shows need the user or
//! finished, and posts each change, by the app's rules, once it waited out
//! the delay, unless the app is running then: the app posts its own.
//!
//! It joins a running core and never starts one, keeps nothing of its own
//! beyond a status report, and reads the app's settings, mutes, and saved
//! tabs again whenever they change.

pub(crate) mod lock;
mod report;

pub use lock::Lock;
pub use report::Report;

use crate::{
    catalog::Messages,
    paths::Paths,
    post::Poster,
    saved::{View, Watched, read_tabs},
};
use sheprd_backend::{TerminalId, TerminalInfo};
use sheprd_core_client::{Core, Endpoint};
use sheprd_daemon::{
    client::{
        ConnectOptions, DaemonClient, chat_run_state_to_agent_status, record_to_terminal_info,
    },
    protocol::{ClientKind, StateSnapshot},
};
use sheprd_notify::{
    Heard, News,
    mutes::Mutes,
    presence,
    settings::Config,
    text::{self, Notification},
};
use std::{
    collections::HashSet,
    path::PathBuf,
    time::{Duration, Instant},
};

/// How often the core is listed.
const TICK: Duration = Duration::from_secs(1);
/// How long a core that could not be reached is left before trying again.
const RECONNECT: Duration = Duration::from_secs(5);
/// How long the app's executable may be missing before the daemon takes it
/// as removed: far longer than an update takes to put the new one in place.
const APP_GONE: Duration = Duration::from_secs(10 * 60);

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error(transparent)]
    Lock(#[from] lock::Error),
}

/// What `serve` was started with.
#[derive(Clone, Debug)]
pub struct Options {
    /// The app's executable, which posts on macOS and Windows and takes
    /// the link of a click on Linux.
    pub app: PathBuf,
}

/// Runs until the process is stopped.
pub fn serve(paths: &Paths, options: Options) -> Result<(), Error> {
    let _lock = Lock::take(&paths.daemon_lock())?;
    let mut report = Report::new(paths.report());
    report.started(
        std::env::current_exe()
            .ok()
            .and_then(|exe| program_stamp(&exe)),
    );
    let config_dir = paths.config.clone();
    let herdr_config = sheprd_client::local_path::herdr_config_path(sheprd_client::local_var);
    let files = Config::files(&paths.config, &herdr_config).to_vec();
    let mut config = Watched::new(files, move || {
        Config::load(&config_dir, &herdr_config)
            .map_err(|error| tracing::warn!(%error, "Cannot read Sheprd's settings"))
            .ok()
    });
    // Settings that fail to read never stand in for the user's: the last
    // ones read stay, and before any could be read nothing posts.
    let mut settled: Option<Config> = None;
    let mutes_path = paths.mutes();
    let mut mutes = Watched::new(vec![mutes_path.clone()], move || Mutes::load(&mutes_path));
    let tabs_path = paths.saved_tabs();
    let mut tabs = Watched::new(vec![tabs_path.clone()], move || read_tabs(&tabs_path));
    let scope = local_scope();
    tracing::info!(
        version = crate::version(),
        scope = scope.as_deref().unwrap_or("none"),
        "Posting while Sheprd is closed"
    );
    let mut messages = None;
    let mut gone = Gone::default();
    let app = options.app.clone();
    let mut poster = Poster::new(options.app);
    // Clicks reach the app as links outside macOS, so tags are signed there.
    let click_key = if cfg!(target_os = "macos") {
        None
    } else {
        sheprd_notify::clicks::load_or_create(&sheprd_notify::clicks::key_path(&paths.state))
            .map_err(
                |error| tracing::warn!(%error, "Cannot make the click key; clicks open nothing"),
            )
            .ok()
    };
    let mut core: Option<Core> = None;
    let mut sheprd_daemon: Option<DaemonClient> = None;
    let mut next_connect = Instant::now();
    let mut next_daemon_connect = Instant::now();
    let mut heard = Heard::<()>::default();
    let mut seen = String::new();
    loop {
        std::thread::sleep(TICK);
        if gone.removed(&app, Instant::now()) {
            // Nothing will start the app again, so nothing would ever remove
            // the service: a removed app leaves no daemon behind.
            tracing::info!(app = %app.display(), "Sheprd was removed; removing this service");
            if let Err(error) = crate::service::remove_from_inside(paths) {
                tracing::warn!(%error, "Cannot remove the service");
            }
            return Ok(());
        }
        if let Some(read) = config.current() {
            settled = Some(read.clone());
        }
        let Some(config) = settled.clone() else {
            core = None;
            sheprd_daemon = None;
            heard = Heard::default();
            continue;
        };
        let settings = config.notifications;
        if !settings.background() {
            // Off: let go of the core and daemon and start afresh when turned on.
            core = None;
            sheprd_daemon = None;
            heard = Heard::default();
            continue;
        }
        let language = config.language.clone().unwrap_or_default();
        let messages = match &mut messages {
            Some((shown, messages)) if *shown == language => &*messages,
            slot => &slot.insert((language.clone(), Messages::new(&language))).1,
        };
        if core.as_ref().is_none_or(Core::is_lost) {
            if core.take().is_some() {
                report.disconnected();
            }
            if Instant::now() >= next_connect {
                next_connect = Instant::now() + RECONNECT;
                match connect() {
                    Ok(joined) => {
                        tracing::info!("Listening to herdr-core");
                        report.connected();
                        core = Some(joined);
                    }
                    Err(error) => {
                        tracing::debug!(%error, "No herdr-core to listen to yet");
                    }
                }
            }
        }
        if sheprd_daemon
            .as_ref()
            .is_none_or(|client| !client.is_connected())
        {
            sheprd_daemon = None;
            if Instant::now() >= next_daemon_connect {
                next_daemon_connect = Instant::now() + RECONNECT;
                match connect_sheprd_daemon() {
                    Ok(joined) => {
                        tracing::info!("Listening to sheprd-acp daemon");
                        report.connected();
                        sheprd_daemon = Some(joined);
                    }
                    Err(error) => {
                        tracing::debug!(%error, "No sheprd-acp daemon to listen to yet");
                    }
                }
            }
        }
        if core.is_none() && sheprd_daemon.is_none() {
            continue;
        }
        let read = Instant::now();
        let mut infos: Vec<TerminalInfo> = Vec::new();
        if let Some(joined) = &core {
            match joined.list(false) {
                Ok(list) => {
                    // A recovered chat runs in a new terminal that the saved tabs
                    // may still name by its old one until the app opens again.
                    let replacements = sheprd_core_client::chat_recovery::mapping(
                        list.terminals
                            .iter()
                            .map(|terminal| (terminal.address.as_str(), &terminal.labels)),
                    );
                    if let (false, Some(scope), Some(saved)) = (
                        replacements.is_empty(),
                        scope.as_deref(),
                        tabs.current_mut(),
                    ) {
                        saved.remap(scope, &replacements);
                    }
                    infos.extend(
                        list.terminals.iter().filter_map(|terminal| {
                            sheprd_core_client::terminal_info(terminal).ok()
                        }),
                    );
                }
                Err(error) => {
                    tracing::debug!(%error, "Lost herdr-core");
                    core = None;
                    report.disconnected();
                }
            }
        }
        if let Some(daemon) = &sheprd_daemon {
            match daemon.list_state() {
                Ok(snapshot) => infos.extend(daemon_infos(&snapshot)),
                Err(error) => {
                    tracing::debug!(%error, "Lost sheprd-acp daemon");
                    sheprd_daemon = None;
                }
            }
        }
        if core.is_none() && sheprd_daemon.is_none() {
            continue;
        }
        let view = View {
            scope: scope.as_deref(),
            tabs: tabs.current().as_ref(),
            mutes: mutes.current(),
        };
        let listed = describe_agents(&infos, &view);
        if listed != seen {
            tracing::debug!(agents = %listed, "Agents now");
            seen = listed;
        }
        let posts = step(
            &mut heard,
            &view,
            &infos,
            read,
            Instant::now(),
            settings.delay(),
        );
        for (terminal, news) in posts {
            if !settings.tells(news) {
                continue;
            }
            // The app posts its own while it runs.
            if presence::app_posting(&paths.app_lock()) {
                tracing::debug!(%terminal, "Sheprd is running; it posts this one");
                continue;
            }
            let info = infos.iter().find(|info| info.id == terminal);
            let notification =
                describe(&terminal, info, &view, messages, news, click_key.as_deref());
            match poster.post(&notification) {
                Ok(()) => {
                    tracing::info!(tag = notification.tag, "Posted");
                    report.posted();
                }
                Err(error) => {
                    tracing::warn!(%error, "Cannot post a notification");
                    report.failed(&error.to_string());
                }
            }
        }
    }
}

/// The size and modification time of the program at `exe`, which an
/// update changes.
pub fn program_stamp(exe: &std::path::Path) -> Option<(u64, u64)> {
    let meta = std::fs::metadata(exe).ok()?;
    let modified = meta
        .modified()
        .ok()?
        .duration_since(std::time::UNIX_EPOCH)
        .ok()?
        .as_secs();
    Some((meta.len(), modified))
}

/// Notices the app's executable going missing, checked once a minute.
#[derive(Default)]
struct Gone {
    checked: Option<Instant>,
    missing_since: Option<Instant>,
}

impl Gone {
    /// Whether `app` has been missing for [`APP_GONE`] at `now`.
    fn removed(&mut self, app: &std::path::Path, now: Instant) -> bool {
        if self
            .checked
            .is_some_and(|checked| now.saturating_duration_since(checked) < Duration::from_secs(60))
        {
            return false;
        }
        self.checked = Some(now);
        if app.exists() {
            self.missing_since = None;
            return false;
        }
        let since = *self.missing_since.get_or_insert(now);
        now.saturating_duration_since(since) >= APP_GONE
    }
}

/// Joins this computer's core as the app finds it.
fn connect() -> Result<Core, sheprd_core_client::Error> {
    let endpoint = Endpoint::resolve(sheprd_client::login_env::var)?;
    Core::connect(&endpoint)
}

/// Joins a running local `sheprd-acp daemon` without auto-starting one.
fn connect_sheprd_daemon() -> Result<DaemonClient, sheprd_daemon::Error> {
    DaemonClient::connect_default(ConnectOptions {
        client: ClientKind::Cli,
        auto_start: false,
        ..ConnectOptions::default()
    })
}

/// Converts a `sheprd-acp daemon` state snapshot (terminals + chats) into
/// [`TerminalInfo`] entries for notification tracking.
pub(crate) fn daemon_infos(snapshot: &StateSnapshot) -> Vec<TerminalInfo> {
    let mut out: Vec<TerminalInfo> = snapshot
        .terminals
        .iter()
        .filter(|rec| !rec.closed)
        .map(record_to_terminal_info)
        .collect();
    for chat in snapshot.chats.iter().filter(|c| !c.archived) {
        let Ok(id) = TerminalId::new(format!("sheprd-chat-{}", chat.thread_id)) else {
            continue;
        };
        out.push(TerminalInfo {
            agent: chat_run_state_to_agent_status(chat.run_state),
            cwd: (!chat.cwd.trim().is_empty()).then(|| PathBuf::from(&chat.cwd)),
            foreground: None,
            id,
            labels: Default::default(),
            name: chat.title.clone(),
            reporter: Some(chat.agent.name().to_owned()),
            state: sheprd_backend::RunState::Running,
            title: chat.title.clone(),
        });
    }
    out
}

/// The saved tabs' scope of this computer's daemon, as the app names it.
fn local_scope() -> Option<String> {
    sheprd_client::ConnectTarget::Local
        .socket_path()
        .ok()
        .map(|path| format!("local:{}", path.display()))
}

/// Hears the terminals `infos` listed at `read` that the app shows, and
/// returns the news due to post `now`.
fn step(
    heard: &mut Heard<()>,
    view: &View<'_>,
    infos: &[TerminalInfo],
    read: Instant,
    now: Instant,
    delay: Duration,
) -> Vec<(TerminalId, News)> {
    // Only agents the app shows: a terminal started outside it could not
    // be opened from the notification.
    let shown: Vec<&TerminalInfo> = infos
        .iter()
        .filter(|info| view.tab(&info.id).is_some())
        .collect();
    let known: HashSet<&TerminalId> = shown.iter().map(|info| &info.id).collect();
    let news = heard.hear(
        read,
        shown
            .iter()
            .map(|info| (&info.id, info.agent, sheprd_core_client::agent_kind(info))),
        |terminal| known.contains(terminal),
    );
    for (terminal, news) in news {
        // Muted news is dropped, so unmuting before its delay ends replays
        // nothing, as in the app.
        if !view.silenced(&terminal) {
            heard.push(now, terminal, news);
        }
    }
    heard.forget_due(|terminal| view.silenced(terminal));
    // No sounds here: the app plays them while it runs.
    let _ = heard.take_due(now, delay);
    heard
        .take_posts(now, delay)
        .into_iter()
        .map(|(terminal, news, _)| (terminal, news))
        .collect()
}

/// Each listed terminal, its agent status, and whether the app shows it,
/// for the debug log.
fn describe_agents(infos: &[TerminalInfo], view: &View<'_>) -> String {
    infos
        .iter()
        .map(|info| {
            let shown = if view.tab(&info.id).is_some() {
                ""
            } else {
                " (not shown)"
            };
            format!("{}={:?}{shown}", info.id, info.agent)
        })
        .collect::<Vec<_>>()
        .join(", ")
}

/// The notification about `terminal`'s agent, as the app writes it.
fn describe(
    terminal: &TerminalId,
    info: Option<&TerminalInfo>,
    view: &View<'_>,
    messages: &Messages,
    news: News,
    click_key: Option<&str>,
) -> Notification {
    let agent = info
        .and_then(sheprd_core_client::agent_name)
        .unwrap_or_else(|| text::unnamed_agent(messages));
    let task = info.and_then(|info| info.title.as_deref());
    let place = view.place(terminal);
    // The daemon has no chat to read a request from: the app shows it.
    let text = text::compose(news, None, &agent, task, place.as_deref(), messages);
    Notification {
        tag: click_key.map_or_else(
            || text::tag(terminal),
            |key| sheprd_notify::clicks::signed_tag(key, terminal),
        ),
        title: text.title,
        body: text.body.unwrap_or_default(),
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests;
