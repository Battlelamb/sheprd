//! The app's one supervisor of the remote control daemon. It follows the
//! `[remote]` settings with its own serial loader, brings the installed
//! service in line whenever they change, and asks the daemon for its status:
//! often while Settings or the pairing dialog shows it, rarely for the status
//! bar alone, and not at all while remote control is off. Every request and
//! service change runs on the background executor.

use super::service::{self, Outcome};
use crate::{config::RemoteConfig, i18n::Localize};
use gpui::{App, BackgroundExecutor, Global, Task};
use sheprd_remote_control::app::firewall::Approval;
use sheprd_remote_control::app::firewalld::{Change, Error as FirewallError, Plan};
use sheprd_remote_control::control::browser_tabs::BrowserTabs;
use sheprd_remote_control::control::displays::DisplaySessions;
use sheprd_remote_control::control::machines::MachineSessions;
use sheprd_remote_control::control::pull_requests::PullRequests;
use sheprd_remote_control::control::usage::ProviderUsage;
use sheprd_remote_control::control::{self, Device, DeviceId, Request, Response, Status};

#[cfg(target_os = "macos")]
mod browser_live;
mod browser_tabs;
mod changes;
mod device_live;
mod displays;
mod firewalld;
pub(crate) use firewalld::Notice;
use firewalld::Pending;
mod github;
mod heal;
mod host;
mod links;
mod machines;
mod pull_requests;
mod push_status;
mod secrets;
pub(crate) use secrets::Take;
mod update;
mod usage;
pub(crate) use links::Links;
use std::{
    cell::Cell,
    path::{Path, PathBuf},
    rc::Rc,
    sync::Arc,
    time::{Duration, Instant},
};
use update::Updates;

/// How often the supervisor looks at what needs doing.
const TICK: Duration = Duration::from_millis(500);
/// How often the daemon is asked while something shows its details.
const WATCHED: Duration = Duration::from_secs(2);
/// How often it is asked for the title bar's indicator alone: often
/// enough that a phone connecting or leaving shows without a click.
const UNWATCHED: Duration = Duration::from_secs(3);
/// How many times quit retries `Shutdown` after an in-flight start or restart
/// finishes, while a newly launched daemon finishes binding its control socket.
const QUIT_SHUTDOWN_ATTEMPTS: u32 = 15;
const QUIT_SHUTDOWN_RETRY: Duration = Duration::from_millis(200);

/// Sends one control request and waits for the answer. Blocking.
pub(crate) type Send = fn(&Path, &Request) -> Result<Response, control::Error>;
/// Brings the service in line with a config. Blocking.
type Reconcile = fn(&RemoteConfig, Send) -> crate::Result<Outcome>;
/// Restarts the service from the binary beside the app. Blocking.
type Restart = fn(&RemoteConfig) -> crate::Result<Outcome>;
/// How long the firewall's approval of the service's daemon lasts. Blocking.
type CheckApproval = fn() -> Approval;
/// Plans the firewalld change a config needs, without elevating anything.
/// Blocking.
type PlanFirewall = fn(&RemoteConfig) -> Result<Plan, FirewallError>;
/// Carries out an approved firewalld change. Blocking: it may wait on the
/// person at the `pkexec` dialog.
type ApplyFirewall = fn(&RemoteConfig, &Change) -> Result<(), FirewallError>;

/// What the daemon last said about itself.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) enum Health {
    /// Remote control is off.
    #[default]
    Off,
    /// On, and not asked yet.
    Unknown,
    /// Boxed: a status with its relays and shares is far larger than the
    /// other states.
    Running(Box<Status>),
    /// On, but the daemon did not answer; why, for a person.
    NotRunning(String),
}

/// Keeps the daemon's details fresh while held: Settings' page and the
/// pairing dialog each hold one.
pub(crate) struct Lease(Rc<Cell<usize>>);

impl Drop for Lease {
    fn drop(&mut self) {
        self.0.set(self.0.get().saturating_sub(1));
    }
}

/// What a window needs to ask the daemon something itself.
#[derive(Clone)]
pub(crate) struct Client {
    address: PathBuf,
    send: Send,
    executor: BackgroundExecutor,
}

impl Client {
    /// Sends `request` on the background executor.
    pub(crate) fn request(&self, request: Request) -> Task<Result<Response, control::Error>> {
        let (address, send) = (self.address.clone(), self.send);
        self.executor.spawn(async move { send(&address, &request) })
    }

    /// Sends `request` and forgets the answer, as a closing dialog does.
    pub(crate) fn notify(&self, request: Request) {
        self.request(request).detach();
    }
}

pub(crate) struct Supervisor {
    // keep-sorted start
    /// Where the daemon listens; `None` without a state directory.
    address: Option<PathBuf>,
    /// Carries out an approved firewalld change. Blocking.
    apply_firewall: ApplyFirewall,
    /// How long the firewall's approval of the running daemon lasts, as
    /// last checked after a service change.
    approval: Approval,
    browser_tabs: Option<Arc<BrowserTabs>>,
    browser_tabs_sent: Option<Arc<BrowserTabs>>,
    /// Answering phones' questions about workspaces.
    changes: changes::Changes,
    check_approval: CheckApproval,
    /// The `[remote]` settings as last loaded.
    config: RemoteConfig,
    devices: Option<Vec<Device>>,
    /// On-demand live remote/Android display frame polling for connected phones.
    display_frames: displays::DisplayFrames,
    displays: Option<Arc<DisplaySessions>>,
    displays_sent: Option<Arc<DisplaySessions>>,
    /// Why the last service change failed, until the next one.
    failure: Option<Arc<crate::Error>>,
    /// Whether a firewalld apply is running now.
    firewall_applying: bool,
    /// Why the firewalld port is not open, until the next service change.
    firewall_notice: Option<Notice>,
    /// The change waiting for the person's approval in its dialog.
    firewall_pending: Option<Pending>,
    /// Whether a firewalld plan has been recorded since the app started.
    firewall_planned: bool,
    /// In-flight firewalld apply, awaited on quit.
    firewall_task: Option<Task<()>>,
    /// Lending the main GitHub account to phones.
    github: github::Lending,
    /// Self-healing watcher that restarts an unresponsive daemon with backoff.
    heal: heal::Watcher,
    health: Health,
    /// Linked hosts' push status, for Settings.
    host_push: push_status::HostPushes,
    /// The status marks set in Sheprd (`status_icons`), by config name,
    /// which the phone's lists draw too.
    indicators: Option<&'static str>,
    /// The set the running daemon last took.
    indicators_sent: Option<&'static str>,
    last_poll: Option<Instant>,
    /// Pairing phones with the other hosts this app connects to.
    links: Links,
    /// Whether the settings were loaded once, before which nothing changes.
    loaded: bool,
    /// On-demand live VM frame polling for connected phones.
    machine_frames: machines::MachineFrames,
    machines: Option<Arc<MachineSessions>>,
    machines_sent: Option<Arc<MachineSessions>>,
    /// Plans the firewalld change a config needs, without elevating.
    /// Blocking.
    plan_firewall: PlanFirewall,
    /// Ask now rather than at the next interval.
    poke: bool,
    polling: bool,
    pull_requests: Option<Arc<PullRequests>>,
    pull_requests_checked: Option<Instant>,
    pull_requests_sent: Option<Arc<PullRequests>>,
    pull_requests_sent_at: Option<Instant>,
    /// How the daemon's iPhone pushes leave it, asked while Settings
    /// watches; `None` until asked, or from a daemon too old to say.
    push_status: Option<control::push::PushStatus>,
    quitting: bool,
    reconcile: Reconcile,
    /// In-flight service reconcile or restart, awaited on quit before the final
    /// `Shutdown` so a replacement cannot start after quit already ran.
    reconcile_task: Option<Task<bool>>,
    reconciling: bool,
    restart: Restart,
    /// Offering `sheprd modal secret` cards to phones.
    secrets: secrets::Secrets,
    send: Send,
    /// Local chat panes known to have an active read-only share.
    shared_panes: std::collections::BTreeSet<String>,
    /// The settings the service was last brought in line with.
    synced: Option<RemoteConfig>,
    /// Where the app's updater stands, and a phone's update running.
    updates: Updates,
    usage: Option<Arc<ProviderUsage>>,
    usage_refresh_requested: bool,
    usage_sent: Option<Arc<ProviderUsage>>,
    usage_sent_at: Option<Instant>,
    voice_polling: bool,
    watchers: Rc<Cell<usize>>,
    // keep-sorted end
}

impl Default for Supervisor {
    fn default() -> Self {
        Self {
            // keep-sorted start
            address: super::state_dir().ok().map(|dir| control::address(&dir)),
            apply_firewall: host::apply_firewall_host,
            approval: Approval::Lasting,
            browser_tabs: None,
            browser_tabs_sent: None,
            changes: changes::Changes::default(),
            check_approval: host::check_approval_host,
            config: RemoteConfig::default(),
            devices: None,
            display_frames: displays::DisplayFrames::default(),
            displays: None,
            displays_sent: None,
            failure: None,
            firewall_applying: false,
            firewall_notice: None,
            firewall_pending: None,
            firewall_planned: false,
            firewall_task: None,
            github: github::Lending::default(),
            heal: heal::Watcher::default(),
            health: Health::Off,
            host_push: push_status::HostPushes::default(),
            indicators: None,
            indicators_sent: None,
            last_poll: None,
            links: Links::default(),
            loaded: false,
            machine_frames: machines::MachineFrames::default(),
            machines: None,
            machines_sent: None,
            plan_firewall: host::plan_firewall_host,
            poke: false,
            polling: false,
            pull_requests: None,
            pull_requests_checked: None,
            pull_requests_sent: None,
            pull_requests_sent_at: None,
            push_status: None,
            quitting: false,
            reconcile: host::reconcile_host,
            reconcile_task: None,
            reconciling: false,
            restart: host::restart_host,
            secrets: secrets::Secrets::default(),
            send: control::request,
            shared_panes: std::collections::BTreeSet::new(),
            synced: None,
            updates: Updates::default(),
            usage: None,
            usage_refresh_requested: false,
            usage_sent: None,
            usage_sent_at: None,
            voice_polling: false,
            watchers: Rc::default(),
            // keep-sorted end
        }
    }
}

impl Global for Supervisor {}

/// Sends `Shutdown` to the daemon on quit. When an in-flight start or restart
/// just launched a replacement, retries briefly while the new process binds its
/// control socket so `keep_running = false` does not leave it running.
async fn shutdown_daemon(
    executor: &BackgroundExecutor,
    address: PathBuf,
    send: Send,
    launched: bool,
) {
    let attempts = if launched { QUIT_SHUTDOWN_ATTEMPTS } else { 1 };
    for attempt in 0..attempts {
        let target = address.clone();
        let result = executor
            .spawn(async move { send(&target, &Request::Shutdown) })
            .await;
        match result {
            Ok(_) => return,
            Err(control::Error::Connect(_) | control::Error::NoAnswer)
                if attempt + 1 < attempts =>
            {
                executor.timer(QUIT_SHUTDOWN_RETRY).await;
            }
            Err(error) => {
                tracing::debug!(%error, "Remote control daemon did not take the shutdown");
                return;
            }
        }
    }
    tracing::debug!("Remote control daemon did not answer shutdown after restart");
}

impl Supervisor {
    /// Installs the app's supervisor. Native test modes never do, so they
    /// never touch a service.
    pub(crate) fn install(cx: &mut App) {
        cx.set_global(Self::default());
        super::nearby::Station::install(cx);
        Self::start(cx);
    }

    fn start(cx: &mut App) {
        crate::config::watch::follow(cx, "remote", |config| config.remote, Self::apply_config)
            .detach();
        crate::config::watch::follow(
            cx,
            "status icons", // i18n: data
            |config| config.status_icons.as_str(),
            Self::apply_indicators,
        )
        .detach();
        cx.on_app_quit(Self::quit).detach();
        cx.spawn(async move |cx| {
            loop {
                cx.background_executor().timer(TICK).await;
                #[cfg(target_os = "macos")]
                cx.update(crate::browser::live::expire);
                cx.update(Self::tick);
            }
        })
        .detach();
    }

    /// Stops further supervision and waits for any in-flight reconcile,
    /// restart, or firewalld apply before sending the final `Shutdown`
    /// (when `keep_running` is off), so an automatic restart cannot launch a
    /// replacement after quit and a finished apply is its last word on the
    /// port.
    pub(super) fn quit(cx: &mut App) -> Task<()> {
        let supervisor = cx.global_mut::<Self>();
        supervisor.quitting = true;
        supervisor.heal.note_off();
        let pending = supervisor
            .reconciling
            .then(|| supervisor.reconcile_task.take())
            .flatten();
        let firewall = supervisor.firewall_task.take();
        let stop = supervisor.config.enabled && !supervisor.config.keep_running;
        let (address, send) = (supervisor.address.clone(), supervisor.send);
        let executor = cx.background_executor().clone();
        cx.spawn(async move |_| {
            let launched = match pending {
                Some(pending) => pending.await,
                None => false,
            };
            if let Some(firewall) = firewall {
                firewall.await;
            }
            if let (true, Some(address)) = (stop, address) {
                shutdown_daemon(&executor, address, send, launched).await;
            }
        })
    }

    fn apply_config(cx: &mut App, config: RemoteConfig) {
        let supervisor = cx.global_mut::<Self>();
        if supervisor.loaded && supervisor.config == config {
            return;
        }
        supervisor.loaded = true;
        supervisor.config = config;
        supervisor.heal.reset();
        Self::tick(cx);
        cx.refresh_windows();
    }

    /// Takes the status marks set in Sheprd, for the next poll to send.
    pub(super) fn apply_indicators(cx: &mut App, name: &'static str) {
        let supervisor = cx.global_mut::<Self>();
        if supervisor.indicators != Some(name) {
            supervisor.indicators = Some(name);
            supervisor.poke = true;
        }
    }

    /// Starts what is due: a service change for new settings, then a poll.
    pub(crate) fn tick(cx: &mut App) {
        crate::display::simulator::expire(cx);
        let executor = cx.background_executor().clone();
        let supervisor = cx.global_mut::<Self>();
        if supervisor.quitting || !supervisor.loaded {
            return;
        }
        // Linked hosts have daemons of their own, asked whether or not this
        // computer's runs or answers, while Settings watches.
        if supervisor.watchers.get() > 0 {
            Self::refresh_hosts(cx);
        }
        let supervisor = cx.global_mut::<Self>();
        // Presence runs the nearby helper while the daemon it reports to
        // does.
        {
            let presence = supervisor.config.enabled
                && supervisor.config.presence
                && matches!(supervisor.health, Health::Running(_));
            super::nearby::Station::set_presence(cx, presence);
        }
        let supervisor = cx.global_mut::<Self>();
        if !supervisor.reconciling && supervisor.synced.as_ref() != Some(&supervisor.config) {
            supervisor.reconciling = true;
            let (config, reconcile, send, check, plan) = (
                supervisor.config.clone(),
                supervisor.reconcile,
                supervisor.send,
                supervisor.check_approval,
                supervisor.plan_firewall,
            );
            let task = executor.spawn(async move {
                let result = reconcile(&config, send);
                let approval = host::approval_after(&config, &result, check);
                let firewall = host::plan_after(&config, &result, plan);
                (config, result, approval, firewall)
            });
            let pending = cx.spawn(async move |cx| {
                let (config, result, approval, firewall) = task.await;
                let launched = matches!(result, Ok(Outcome::Installed | Outcome::Started));
                cx.update(|cx| {
                    cx.global_mut::<Self>().reconciled(
                        config,
                        result,
                        approval,
                        firewall,
                        heal::ReconcileKind::Config,
                    );
                    Self::settle_firewall_dialog(cx);
                    cx.refresh_windows();
                });
                launched
            });
            cx.global_mut::<Self>().reconcile_task = Some(pending);
        }
        let supervisor = cx.global_mut::<Self>();
        if !supervisor.config.enabled {
            supervisor.heal.note_off();
            if supervisor.health != Health::Off || supervisor.devices.is_some() {
                supervisor.health = Health::Off;
                supervisor.devices = None;
                supervisor.push_status = None;
                cx.refresh_windows();
            }
            return;
        }
        if supervisor.health == Health::Off {
            supervisor.health = Health::Unknown;
        }
        if !supervisor.reconciling
            && !supervisor.polling
            && supervisor.synced.as_ref() == Some(&supervisor.config)
            && supervisor.heal.should_heal(Instant::now())
        {
            Self::start_restart(cx, true);
            return;
        }
        Self::poll_changes(cx);
        Self::poll_github_leases(cx);
        Self::poll_voice(cx);
        Self::poll_machine_frames(cx);
        Self::poll_display_frames(cx);
        Self::poll_device_live(cx);
        #[cfg(target_os = "macos")]
        Self::poll_browser_live(cx);
        Self::poll_secrets(cx);
        let supervisor = cx.global_mut::<Self>();
        let watched = supervisor.watchers.get() > 0;
        let interval = if watched { WATCHED } else { UNWATCHED };
        let due = supervisor.poke
            || supervisor
                .last_poll
                .is_none_or(|last| last.elapsed() >= interval);
        let Some(address) = supervisor
            .address
            .clone()
            .filter(|_| due && !supervisor.polling)
        else {
            return;
        };
        supervisor.polling = true;
        supervisor.poke = false;
        supervisor.last_poll = Some(Instant::now());
        let send = supervisor.send;
        let indicators = supervisor
            .indicators
            .filter(|name| supervisor.indicators_sent != Some(*name));
        let pull_requests = supervisor.pull_requests.clone().filter(|snapshot| {
            supervisor.pull_requests_sent.as_ref() != Some(snapshot)
                || supervisor
                    .pull_requests_sent_at
                    .is_none_or(|sent| sent.elapsed() >= Duration::from_secs(30))
        });
        let browser_tabs = supervisor
            .browser_tabs
            .clone()
            .filter(|snapshot| supervisor.browser_tabs_sent.as_ref() != Some(snapshot));
        let phone_connected = matches!(
            &supervisor.health,
            Health::Running(status) if status.connected > 0
        );
        let usage = supervisor.usage.clone().filter(|snapshot| {
            supervisor.usage_sent.as_ref() != Some(snapshot)
                || (phone_connected
                    && supervisor
                        .usage_sent_at
                        .is_none_or(|sent| sent.elapsed() >= Duration::from_secs(5)))
        });
        let machines =
            machines::snapshot_if_unsent(&supervisor.machines, &supervisor.machines_sent);
        let displays =
            displays::snapshot_if_unsent(&supervisor.displays, &supervisor.displays_sent);
        let outgoing = supervisor.links.outgoing();
        let update = supervisor.updates.outgoing();
        let task = executor.spawn(async move {
            let status = send(&address, &Request::Status);
            // Every poll: the title bar shows whether any phone is paired.
            let devices = status.is_ok().then(|| send(&address, &Request::Devices));
            // Only Settings shows it, so only while it watches.
            let push = (watched && status.is_ok()).then(|| send(&address, &Request::PushStatus));
            // The daemon keeps the set across restarts; it is sent again
            // only when it changes or a poll found the daemon down.
            let sent = indicators.filter(|name| {
                status.is_ok()
                    && send(
                        &address,
                        &Request::Indicators {
                            set: (*name).to_owned(),
                        },
                    )
                    .is_ok()
            });
            let sent_prs = pull_requests.filter(|snapshot| {
                status.is_ok()
                    && matches!(
                        send(
                            &address,
                            &Request::PullRequests {
                                snapshot: snapshot.as_ref().clone(),
                            },
                        ),
                        Ok(Response::Done)
                    )
            });
            let sent_tabs = browser_tabs.filter(|snapshot| {
                status.is_ok()
                    && matches!(
                        send(
                            &address,
                            &Request::BrowserTabs {
                                snapshot: snapshot.as_ref().clone(),
                            },
                        ),
                        Ok(Response::Done)
                    )
            });
            let mut usage_refresh_asked = false;
            let sent_usage = usage.filter(|snapshot| {
                if status.is_err() {
                    return false;
                }
                match send(
                    &address,
                    &Request::Usage {
                        snapshot: snapshot.as_ref().clone(),
                    },
                ) {
                    Ok(Response::Usage { refresh_requested }) => {
                        usage_refresh_asked = refresh_requested;
                        true
                    }
                    _ => false,
                }
            });
            let sent_machines = machines.filter(|snapshot| {
                status.is_ok()
                    && matches!(
                        send(
                            &address,
                            &Request::Machines {
                                snapshot: snapshot.as_ref().clone(),
                            },
                        ),
                        Ok(Response::Done)
                    )
            });
            let hosts = status
                .is_ok()
                .then(|| links::exchange(&address, send, outgoing));
            let update_asked = update.filter(|_| status.is_ok()).is_some_and(|update| {
                matches!(
                    send(
                        &address,
                        &Request::AppUpdate {
                            instance: std::process::id(),
                            update,
                        },
                    ),
                    Ok(Response::AppUpdate { requested: true })
                )
            });
            let sent_displays = displays::send_snapshot(&address, send, status.is_ok(), displays);
            let sent = (
                sent,
                sent_prs,
                sent_tabs,
                sent_usage,
                usage_refresh_asked,
                sent_machines,
                sent_displays,
            );
            (status, devices, push, sent, hosts, update_asked)
        });
        cx.spawn(async move |cx| {
            let (
                status,
                devices,
                push,
                (
                    sent,
                    sent_prs,
                    sent_tabs,
                    sent_usage,
                    usage_refresh_asked,
                    sent_machines,
                    sent_displays,
                ),
                hosts,
                update_asked,
            ) = task.await;
            cx.update(|cx| {
                let supervisor = cx.global_mut::<Self>();
                let push_changed = match push {
                    Some(push) => supervisor.push_polled(push),
                    // A daemon that stopped answering no longer says how
                    // its pushes leave it.
                    None if status.is_err() => supervisor.push_status.take().is_some(),
                    None => false,
                };
                if update_asked {
                    supervisor.updates.requested();
                }
                if usage_refresh_asked {
                    supervisor.usage_refresh_requested = true;
                }
                if status.is_err() {
                    supervisor.indicators_sent = None;
                    supervisor.pull_requests_sent = None;
                    supervisor.pull_requests_sent_at = None;
                    supervisor.browser_tabs_sent = None;
                    supervisor.usage_sent = None;
                    supervisor.usage_sent_at = None;
                    supervisor.machines_sent = None;
                    supervisor.displays_sent = None;
                    supervisor.links.lost();
                } else if sent.is_some() {
                    supervisor.indicators_sent = sent;
                }
                if let Some(sent) = sent_tabs {
                    supervisor.browser_tabs_sent = Some(sent);
                }
                if let Some(sent) = sent_usage {
                    supervisor.usage_sent = Some(sent);
                    supervisor.usage_sent_at = Some(Instant::now());
                }
                if let Some(sent) = sent_machines {
                    supervisor.machines_sent = Some(sent);
                }
                if let Some(sent) = sent_displays {
                    supervisor.displays_sent = Some(sent);
                }
                if let Some(sent) = sent_prs {
                    supervisor.pull_requests_sent = Some(sent);
                    supervisor.pull_requests_sent_at = Some(Instant::now());
                }
                if supervisor.polled(status, devices) || push_changed || usage_refresh_asked {
                    cx.refresh_windows();
                }
                if let Some(hosts) = hosts {
                    Self::take_incoming(cx, hosts);
                }
            });
        })
        .detach();
    }

    fn reconciled(
        &mut self,
        config: RemoteConfig,
        result: crate::Result<Outcome>,
        approval: Approval,
        firewall: Result<Plan, FirewallError>,
        kind: heal::ReconcileKind,
    ) {
        self.reconciling = false;
        self.approval = approval;
        self.record_firewall_plan(&config, firewall);
        self.poke = !self.quitting;
        let program_missing = matches!(
            &result,
            Err(crate::Error::RemoteControl(
                crate::remote::Error::ProgramMissing
            ))
        );
        let ok = result.is_ok();
        match result {
            Ok(outcome) => {
                tracing::info!(?outcome, enabled = config.enabled, "Remote control service");
                self.pull_requests_sent = None;
                self.pull_requests_sent_at = None;
                self.failure = None;
            }
            Err(error) => {
                tracing::warn!(%error, "Cannot change the remote control service");
                self.failure = Some(Arc::new(error));
            }
        }
        if config.enabled && !self.quitting {
            self.heal
                .note_reconciled(ok, kind, program_missing, Instant::now());
        } else {
            self.heal.note_off();
        }
        // A settings failure is not retried on its own; changing a setting, or
        // Retry in Settings, tries again.
        self.synced = Some(config);
    }

    /// Takes a poll's answers. Returns whether anything shown changed.
    fn polled(
        &mut self,
        status: Result<Response, control::Error>,
        devices: Option<Result<Response, control::Error>>,
    ) -> bool {
        self.polling = false;
        if !self.config.enabled {
            return false;
        }
        let health = match status {
            Ok(Response::Status(status)) => Health::Running(Box::new(status)),
            Ok(_) => Health::NotRunning(super::Error::Unexpected.localize()),
            Err(error) => Health::NotRunning(error.localize()),
        };
        match &health {
            Health::Running(_) => self.heal.note_healthy(),
            Health::NotRunning(_) => self.heal.note_miss(Instant::now()),
            Health::Off | Health::Unknown => {}
        }
        let devices = match devices {
            Some(Ok(Response::Devices { devices })) => Some(devices),
            // Not asked: the last list stands while the daemon runs.
            None if matches!(health, Health::Running(_)) => self.devices.clone(),
            _ => None,
        };
        let changed = health != self.health || devices != self.devices;
        self.health = health;
        self.devices = devices;
        changed
    }

    // Reading, for windows and Settings.

    pub(crate) fn health(cx: &App) -> Health {
        cx.try_global::<Self>()
            .map_or(Health::Off, |supervisor| supervisor.health.clone())
    }

    pub(crate) fn is_pane_shared(pane: &str, cx: &App) -> bool {
        cx.try_global::<Self>().is_some_and(|supervisor| {
            supervisor.shared_panes.contains(pane) || supervisor.viewers(pane).is_some()
        })
    }

    /// How many guests read `pane`'s share now, from this computer's
    /// daemon's last status; `None` when it does not share the pane, or is
    /// older than the count. A share hosted on another computer has none.
    pub(crate) fn pane_viewers(pane: &str, cx: &App) -> Option<usize> {
        cx.try_global::<Self>()?.viewers(pane)
    }

    fn viewers(&self, pane: &str) -> Option<usize> {
        match &self.health {
            Health::Running(status) => status.shares.get(pane).copied(),
            _ => None,
        }
    }

    pub(crate) fn set_pane_shared(cx: &mut App, pane: &str, active: bool) {
        if cx.has_global::<Self>() {
            let supervisor = cx.global_mut::<Self>();
            if active {
                supervisor.shared_panes.insert(pane.to_owned());
            } else {
                supervisor.shared_panes.remove(pane);
            }
        }
    }

    pub(crate) fn devices(cx: &App) -> Option<&[Device]> {
        cx.try_global::<Self>()?.devices.as_deref()
    }

    /// Whether the firewall will block phones once this build of the
    /// daemon changes and it starts again: worth saying while the person is
    /// still at the computer to click Allow.
    pub(crate) fn approval_per_build(cx: &App) -> bool {
        cx.try_global::<Self>().is_some_and(|supervisor| {
            supervisor.config.enabled && supervisor.approval == Approval::ThisBuild
        })
    }

    pub(crate) fn failure(cx: &App) -> Option<Arc<crate::Error>> {
        cx.try_global::<Self>()?.failure.clone()
    }

    /// Whether the service was last changed to run with `relays` as
    /// `[remote] relays`, and is not being changed now: saved settings
    /// reach the daemon only once applied, by a restart.
    pub(crate) fn applied_relays(
        cx: &App,
        relays: &[sheprd_remote_control::app::config::Relay],
    ) -> bool {
        cx.try_global::<Self>().is_some_and(|supervisor| {
            !supervisor.reconciling
                && supervisor
                    .synced
                    .as_ref()
                    .is_some_and(|synced| synced.relays.as_deref() == Some(relays))
        })
    }

    /// Whether the service or its firewall is being changed now.
    pub(crate) fn busy(cx: &App) -> bool {
        cx.try_global::<Self>()
            .is_some_and(|supervisor| supervisor.reconciling || supervisor.firewall_applying)
    }

    /// Phones with a stream open now, for the status bar.
    pub(crate) fn connected(cx: &App) -> usize {
        match cx.try_global::<Self>().map(|supervisor| &supervisor.health) {
            Some(Health::Running(status)) => status.connected,
            _ => 0,
        }
    }

    /// Keeps the details fresh until the lease is dropped, starting now.
    pub(crate) fn lease(cx: &mut App) -> Option<Lease> {
        if !cx.has_global::<Self>() {
            return None;
        }
        let supervisor = cx.global_mut::<Self>();
        supervisor.watchers.set(supervisor.watchers.get() + 1);
        supervisor.poke = true;
        Some(Lease(supervisor.watchers.clone()))
    }

    /// Asks the daemon again at the next tick.
    pub(crate) fn refresh(cx: &mut App) {
        if cx.has_global::<Self>() {
            cx.global_mut::<Self>().poke = true;
        }
    }

    /// Tries the last service change again, as after a failure.
    pub(crate) fn retry(cx: &mut App) {
        if !cx.has_global::<Self>() {
            return;
        }
        let supervisor = cx.global_mut::<Self>();
        supervisor.synced = None;
        supervisor.failure = None;
        supervisor.firewall_notice = None;
        supervisor.firewall_pending = None;
        supervisor.heal.reset();
        // A dialog standing over the old plan goes with it, so its Allow is
        // never a button that carries nothing out.
        Self::settle_firewall_dialog(cx);
        Self::tick(cx);
    }

    /// Restarts the daemon from the binary beside the app, as after a
    /// rebuild or update. Returns false when it is off or already changing.
    pub(crate) fn restart(cx: &mut App) -> bool {
        Self::start_restart(cx, false)
    }

    fn start_restart(cx: &mut App, automatic: bool) -> bool {
        let Some(supervisor) = cx.try_global::<Self>() else {
            return false;
        };
        if supervisor.quitting || supervisor.reconciling || !supervisor.config.enabled {
            return false;
        }
        let (config, restart, check, plan) = (
            supervisor.config.clone(),
            supervisor.restart,
            supervisor.check_approval,
            supervisor.plan_firewall,
        );
        let kind = if automatic {
            heal::ReconcileKind::AutoHeal
        } else {
            heal::ReconcileKind::ManualRestart
        };
        let supervisor = cx.global_mut::<Self>();
        supervisor.reconciling = true;
        supervisor.failure = None;
        if automatic {
            let attempt = supervisor.heal.begin_heal(Instant::now());
            tracing::warn!(
                attempt,
                "Remote control daemon is not answering; restarting automatically"
            );
        } else {
            supervisor.heal.reset();
        }
        let task = cx.background_executor().spawn(async move {
            let result = restart(&config);
            let approval = host::approval_after(&config, &result, check);
            let firewall = host::plan_after(&config, &result, plan);
            (result, config, approval, firewall)
        });
        let pending = cx.spawn(async move |cx| {
            let (result, config, approval, firewall) = task.await;
            let launched = matches!(result, Ok(Outcome::Installed | Outcome::Started));
            cx.update(|cx| {
                cx.global_mut::<Self>()
                    .reconciled(config, result, approval, firewall, kind);
                Self::settle_firewall_dialog(cx);
                cx.refresh_windows();
            });
            launched
        });
        cx.global_mut::<Self>().reconcile_task = Some(pending);
        cx.refresh_windows();
        true
    }

    pub(crate) fn client(cx: &App) -> Option<Client> {
        let supervisor = cx.try_global::<Self>()?;
        Some(Client {
            address: supervisor.address.clone()?,
            send: supervisor.send,
            executor: cx.background_executor().clone(),
        })
    }

    /// Revokes `device` and refreshes the list once the daemon has. `done`
    /// gets the outcome on the UI thread.
    pub(crate) fn revoke(
        cx: &mut App,
        device: DeviceId,
        done: impl FnOnce(Result<(), control::Error>, &mut App) + 'static,
    ) {
        let Some(client) = Self::client(cx) else {
            return;
        };
        let task = client.request(Request::Revoke { device });
        cx.spawn(async move |cx| {
            let result = task.await.map(drop);
            cx.update(|cx| {
                Self::refresh(cx);
                done(result, cx);
            });
        })
        .detach();
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests;
