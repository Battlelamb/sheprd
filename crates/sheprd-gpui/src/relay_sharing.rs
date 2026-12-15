//! Sharing this computer's relays with every machine it connects to, so a
//! relay the user adds once in `[remote] relays` also carries phones to
//! their SSH and cloud machines (`docs/relay-plan.md`, Choosing a relay).
//!
//! Each connected machine's own daemon keeps what each computer shared
//! (`sheprd_remote_control::control::relays`), listens on it at once, and
//! leaves that machine's own `[remote] relays` alone. [`RelaySharing`]
//! offers the list whole: at once when it changes or a machine connects,
//! then now and then, in case a machine lost what it kept. A machine
//! without `sheprd-remote-control` is skipped quietly; no phone reaches it.
//!
//! A private relay's listen token goes with it, so the user's other
//! machines may listen there too; a token changed in Settings is offered
//! again at once.
//!
//! Every fleet host this computer may reach hears them too, whether or not
//! a window opened it: a computer just added to the fleet, say through
//! Nearby, listens on the user's private relays at once, so it stays
//! reachable from anywhere once the user leaves with this one.

mod error;
mod sync;

pub use error::Error;

use crate::device_tags::Daemon;
use gpui::{App, BorrowAppContext, EntityId, Global};
use sheprd_client::ConnectTarget;
use sheprd_remote_control::control::fleet::View;
use std::{
    collections::{BTreeMap, BTreeSet, HashMap},
    sync::atomic::AtomicBool,
    time::{Duration, Instant},
};

/// How soon a machine that did not take the relays is tried again.
const RETRY: Duration = Duration::from_secs(120);
/// How often a machine that took them is told again.
const REFRESH: Duration = Duration::from_secs(600);
/// How long a window's report counts: windows report every poll, so one
/// silent this long has closed.
const WINDOW_SILENCE: Duration = Duration::from_secs(30);

/// Where one machine stands.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct Link {
    /// The relays it last took, whole.
    sent: Option<Vec<String>>,
    last: Option<Instant>,
    running: bool,
    /// A listen token changed since it took them: offer them again.
    resend: bool,
    /// What it took carried a listen token.
    tokens: bool,
}

impl Link {
    /// Whether to offer `relays` now. An empty list is offered once, so a
    /// relay removed while this app was closed is withdrawn too, without
    /// asking every machine again and again when there are none.
    fn due(&self, relays: &[String], now: Instant) -> bool {
        if self.running {
            return false;
        }
        if self.resend {
            return true;
        }
        let since = |wait| {
            self.last
                .is_none_or(|last| now.duration_since(last) >= wait)
        };
        match &self.sent {
            Some(sent) if sent == relays => !relays.is_empty() && since(REFRESH),
            Some(_) => true,
            None => since(RETRY),
        }
    }
}

/// This computer's relays and the name it shares them under, to offer
/// one machine at once: a machine just set up for a phone takes them before
/// the phone first looks for it there, so a phone that cannot reach it
/// directly finds it on a relay rather than giving up on it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Shared {
    source: String,
    relays: Vec<String>,
}

impl Shared {
    /// What this computer shares now; `None` before the settings were read
    /// or while it lists no relay.
    pub(crate) fn current(cx: &App) -> Option<Self> {
        let this = cx.try_global::<RelaySharing>()?;
        let relays = this.relays.clone().filter(|relays| !relays.is_empty())?;
        Some(Self {
            source: this.source.clone(),
            relays,
        })
    }

    /// Offers these relays to the machine `target` reaches; whether it took
    /// them. Blocking: it reads the listen tokens and runs SSH.
    pub(crate) fn share(
        self,
        target: &ConnectTarget,
        cancelled: &AtomicBool,
    ) -> Result<bool, Error> {
        sync::share(target, self.offer(), cancelled)
    }

    /// The offer, with this computer's listen tokens for these relays. Reads
    /// a file: call it off the UI thread.
    fn offer(self) -> sheprd_remote_control::control::relays::Offer {
        sheprd_remote_control::control::relays::Offer {
            tokens: crate::remote::relay_token::shared(&self.relays),
            source: self.source,
            relays: self.relays,
        }
    }
}

/// How far sharing this computer's relays with its other machines got, for
/// Settings to show.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Progress {
    /// Fleet hosts this computer may reach, and machines a window reaches.
    pub(crate) machines: usize,
    /// Those that took the relays as this computer lists them now.
    pub(crate) took: usize,
    /// Those being offered them now.
    pub(crate) running: usize,
}

/// This computer's relays and each connected machine's link.
#[derive(Default)]
pub(crate) struct RelaySharing {
    /// `[remote] relays` here, once the settings were read.
    relays: Option<Vec<String>>,
    /// The name this computer shares under, which each machine keys its
    /// relays by.
    source: String,
    /// What each window reached when it last said, by window: each window
    /// reports its own machines, so one is never taken for all of them.
    windows: HashMap<EntityId, Reached>,
    /// The fleet hosts this computer may reach, as the fleet last said.
    fleet: FleetHosts,
    /// Computers that took a listen token and then left the fleet, by
    /// name: they keep it until the relay's token changes, so Settings
    /// says so until the user dismisses it.
    departed: BTreeSet<String>,
    links: HashMap<String, Link>,
}

/// The machines one window reached, and when it said so.
#[derive(Debug)]
struct Reached {
    machines: BTreeMap<String, ConnectTarget>,
    at: Instant,
}

impl Global for RelaySharing {}

impl RelaySharing {
    pub(crate) fn install(cx: &mut App) {
        cx.set_global(Self {
            source: crate::remote::nearby::host_name(),
            ..Self::default()
        });
        crate::config::watch::follow(
            cx,
            "remote relays", // i18n: data
            // Addresses only: a relay's label is this computer's own words.
            |config| {
                config
                    .remote
                    .relays
                    .unwrap_or_default()
                    .into_iter()
                    .map(|relay| relay.endpoint)
                    .collect()
            },
            Self::set_relays,
        )
        .detach();
    }

    /// The settings named `relays`: every machine hears of a change at once.
    fn set_relays(cx: &mut App, relays: Vec<String>) {
        let changed = cx.update_global::<Self, _>(|this, _| {
            if this.relays.as_ref() == Some(&relays) {
                return false;
            }
            this.relays = Some(relays);
            true
        });
        if changed {
            Self::tick(cx);
        }
    }

    /// A listen token changed here: every machine hears the relays again,
    /// with their tokens.
    pub(crate) fn tokens_changed(cx: &mut App) {
        if !cx.has_global::<Self>() {
            return;
        }
        cx.update_global::<Self, _>(|this, _| {
            for link in this.links.values_mut() {
                link.resend = true;
            }
        });
        Self::tick(cx);
    }

    /// Where sharing stands now.
    pub(crate) fn progress(cx: &App) -> Progress {
        let Some(this) = cx.try_global::<Self>() else {
            return Progress::default();
        };
        this.progress_at(Instant::now())
    }

    fn progress_at(&self, now: Instant) -> Progress {
        let machines = self.machines(now);
        let links = || machines.keys().filter_map(|id| self.links.get(id));
        Progress {
            machines: machines.len(),
            took: links()
                .filter(|link| !link.running && link.sent.is_some() && link.sent == self.relays)
                .count(),
            running: links().filter(|link| link.running).count(),
        }
    }

    /// Settings' Share now: every machine, fleet hosts included, hears the
    /// relays and their tokens again at once, and the fleet is read again
    /// so a host that just joined is among them.
    pub(crate) fn share_now(cx: &mut App) {
        if !cx.has_global::<Self>() {
            return;
        }
        cx.update_global::<Self, _>(|this, _| this.mark_all(Instant::now()));
        if cx.has_global::<crate::fleet::Fleet>() {
            crate::fleet::Fleet::refresh(cx);
        }
        Self::tick(cx);
    }

    /// Whether `id` is to hear the relays again at once.
    #[cfg(test)]
    pub(crate) fn resending(cx: &App, id: &str) -> bool {
        cx.try_global::<Self>()
            .and_then(|this| this.links.get(id))
            .is_some_and(|link| link.resend)
    }

    fn mark_all(&mut self, now: Instant) {
        for id in self.machines(now).into_keys() {
            self.links.entry(id).or_default().resend = true;
        }
    }

    /// A pairing job offered `target` the relays as they were when it
    /// started, outside the offers tracked here: offer it the current ones
    /// again, so a relay removed meanwhile is withdrawn there too.
    pub(crate) fn reoffer(cx: &mut App, target: &ConnectTarget) {
        if !cx.has_global::<Self>() {
            return;
        }
        let now = Instant::now();
        cx.update_global::<Self, _>(|this, _| {
            let ids: Vec<String> = this
                .machines(now)
                .into_iter()
                .filter(|(_, reached)| reached == target)
                .map(|(id, _)| id)
                .collect();
            for id in ids {
                this.links.entry(id).or_default().resend = true;
            }
        });
        Self::tick(cx);
    }

    /// Tells which devices `window` can reach; this computer's own daemon
    /// follows the settings itself, so only other machines count.
    pub(crate) fn reach(cx: &mut App, window: EntityId, reachable: &BTreeMap<String, Daemon>) {
        if !cx.has_global::<Self>() {
            return;
        }
        let machines: BTreeMap<String, ConnectTarget> = reachable
            .iter()
            .filter_map(|(id, daemon)| match daemon {
                Daemon::Local => None,
                Daemon::Remote(target) => Some((id.clone(), target.clone())),
            })
            .collect();
        let now = Instant::now();
        cx.update_global::<Self, _>(|this, _| {
            this.windows.insert(window, Reached { machines, at: now });
            this.forget_unreached(now);
        });
        Self::tick(cx);
    }

    /// The fleet hosts this computer may reach, as [`fleet_hosts`] reads
    /// them: each hears the relays, opened in a window or not.
    pub(crate) fn fleet(cx: &mut App, hosts: FleetHosts) {
        if !cx.has_global::<Self>() {
            return;
        }
        let changed = cx.update_global::<Self, _>(|this, _| this.set_fleet(hosts));
        if changed {
            Self::tick(cx);
        }
    }

    /// Takes the fleet's hosts; whether they changed. A computer that took
    /// a listen token and left this same fleet, or is withheld now, is
    /// noted in [`Self::departed`]: no offer can take the token back, as
    /// the fleet no longer lets this computer reach it.
    fn set_fleet(&mut self, hosts: FleetHosts) -> bool {
        if self.fleet == hosts {
            return false;
        }
        if self.fleet.fleet.is_some() && self.fleet.fleet == hosts.fleet {
            for (id, target) in &self.fleet.hosts {
                let still = hosts.hosts.get(id).is_some_and(Option::is_some);
                let held_token = self.links.get(id).is_some_and(|link| link.tokens);
                if target.is_some() && !still && held_token {
                    let name = self
                        .fleet
                        .names
                        .get(id)
                        .cloned()
                        .unwrap_or_else(|| id.clone());
                    self.departed.insert(name);
                }
            }
        }
        self.fleet = hosts;
        self.forget_unreached(Instant::now());
        true
    }

    /// Computers that left the fleet holding a listen token, by name.
    pub(crate) fn departed(cx: &App) -> Vec<String> {
        cx.try_global::<Self>()
            .map(|this| this.departed.iter().cloned().collect())
            .unwrap_or_default()
    }

    /// Notes `name` as a computer that left holding a token.
    #[cfg(test)]
    pub(crate) fn mark_departed(cx: &mut App, name: &str) {
        cx.update_global::<Self, _>(|this, _| this.departed.insert(name.to_owned()));
    }

    /// Settings' Dismiss: the user changed the tokens, or chose not to.
    pub(crate) fn dismiss_departed(cx: &mut App) {
        if cx.has_global::<Self>() {
            cx.update_global::<Self, _>(|this, _| this.departed.clear());
        }
    }

    /// Every machine some window reaches now, and every fleet host this
    /// computer may reach, but none the fleet withholds. A window that
    /// stopped saying, such as one that closed, counts no longer.
    fn machines(&self, now: Instant) -> BTreeMap<String, ConnectTarget> {
        let windows = self
            .windows
            .values()
            .filter(|reached| now.duration_since(reached.at) < WINDOW_SILENCE)
            .flat_map(|reached| reached.machines.clone());
        let fleet = self
            .fleet
            .hosts
            .iter()
            .filter_map(|(id, target)| Some((id.clone(), target.clone()?)));
        // A window's own target for a host wins over the fleet's.
        let mut machines: BTreeMap<_, _> = fleet.chain(windows).collect();
        machines.retain(|id, _| !matches!(self.fleet.hosts.get(id), Some(None)));
        machines
    }

    /// Drops windows that went quiet, and resets the links of machines no
    /// window reaches, so one that comes back, maybe restarted from
    /// anything, hears the relays again. An offer still running keeps its
    /// link, so it is never started twice.
    fn forget_unreached(&mut self, now: Instant) {
        self.windows
            .retain(|_, reached| now.duration_since(reached.at) < WINDOW_SILENCE);
        let machines = self.machines(now);
        self.links
            .retain(|id, link| link.running || machines.contains_key(id));
    }

    /// Starts the offers that are due.
    fn tick(cx: &mut App) {
        let Some(this) = cx.try_global::<Self>() else {
            return;
        };
        let Some(relays) = this.relays.clone() else {
            return;
        };
        let now = Instant::now();
        let due: Vec<(String, ConnectTarget)> = this
            .machines(now)
            .into_iter()
            .filter(|(id, _)| this.links.get(id).is_none_or(|link| link.due(&relays, now)))
            .collect();
        let source = this.source.clone();
        for (id, target) in due {
            cx.update_global::<Self, _>(|this, _| {
                let link = this.links.entry(id.clone()).or_default();
                link.running = true;
                link.resend = false;
                link.last = Some(now);
            });
            let (source, offered) = (source.clone(), relays.clone());
            let task = cx.background_executor().spawn(async move {
                // Read here, off the UI thread: the tokens are a file.
                let offer = Shared {
                    source,
                    relays: offered,
                }
                .offer();
                let tokens = !offer.tokens.is_empty();
                (tokens, sync::share(&target, offer, &AtomicBool::new(false)))
            });
            let sent = relays.clone();
            cx.spawn(async move |cx| {
                let (tokens, answer) = task.await;
                cx.update(|cx| Self::answered(cx, &id, sent, tokens, answer));
            })
            .detach();
        }
    }

    fn answered(
        cx: &mut App,
        id: &str,
        sent: Vec<String>,
        tokens: bool,
        answer: Result<bool, Error>,
    ) {
        let shared = match answer {
            Ok(shared) => shared,
            Err(error) => {
                tracing::debug!(id, %error, "Could not share relays with a machine");
                false
            }
        };
        let changed = cx.update_global::<Self, _>(|this, _| {
            let Some(link) = this.links.get_mut(id) else {
                return false;
            };
            link.running = false;
            link.sent = shared.then_some(sent);
            // Once taken, a token stays there whatever later offers say.
            link.tokens |= shared && tokens;
            this.relays.as_ref() != link.sent.as_ref() && shared
        });
        // The settings changed while the offer ran: the new list goes now.
        if changed {
            Self::tick(cx);
        }
    }
}

/// The fleet hosts this computer may reach, by the id Devices gives each,
/// in the fleet `fleet`, with their names.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct FleetHosts {
    fleet: Option<String>,
    /// `None` for a host withheld ([`fleet_hosts`]), which hears nothing
    /// even when a window reaches it.
    hosts: BTreeMap<String, Option<ConnectTarget>>,
    names: BTreeMap<String, String>,
}

#[cfg(test)]
impl FleetHosts {
    /// Hosts in the fleet `fleet`, each named by its id.
    pub(crate) fn of(
        fleet: &str,
        hosts: impl IntoIterator<Item = (String, Option<ConnectTarget>)>,
    ) -> Self {
        let hosts: BTreeMap<_, _> = hosts.into_iter().collect();
        Self {
            fleet: Some(fleet.to_owned()),
            names: hosts.keys().map(|id| (id.clone(), id.clone())).collect(),
            hosts,
        }
    }
}

/// The fleet hosts `view` lets this computer reach, keyed by the id Devices
/// gives each: the device the fleet saved for it (`fleet::saved`), or the
/// one a person saved that `covered` names in its place (by fleet device
/// id), so a host also open in a window is offered once. Listen tokens are
/// secrets: a host held or flagged, or one a suspended or equivocating
/// member added, is withheld and hears nothing, even through a window.
pub(crate) fn fleet_hosts(view: Option<&View>, covered: &BTreeMap<String, String>) -> FleetHosts {
    let Some(view) = view else {
        return FleetHosts::default();
    };
    let distrusted =
        |member: &String| view.suspended.contains(member) || view.equivocating.contains(member);
    let mut out = FleetHosts {
        fleet: Some(view.fleet.clone()),
        ..FleetHosts::default()
    };
    for host in &view.hosts {
        let Some(device) = crate::fleet::saved::device_id(&host.id) else {
            continue;
        };
        let id = crate::endpoint::saved_endpoint_id(covered.get(&device).unwrap_or(&device));
        let target = if host.held || host.flagged || distrusted(&host.added_by) {
            None
        } else {
            let Some(target) = host.target.clone() else {
                continue;
            };
            Some(ConnectTarget::Ssh {
                target,
                session: crate::fleet::saved::SESSION.to_owned(),
            })
        };
        out.names.insert(id.clone(), host.name.clone());
        out.hosts.insert(id, target);
    }
    out
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests;
