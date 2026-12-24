//! What each backend reports about its terminals: its agent's status, its
//! folder, and its name, for the chrome of split panes. Read on a short-lived
//! thread every few seconds while a split is shown, never on the UI thread.
//! The same read saves where each tmux shell moved, for a reboot to reopen.

use super::provider::Provider;
use sheprd_backend::{TerminalId, TerminalInfo};
use std::{
    collections::{HashMap, HashSet},
    sync::mpsc::{Receiver, TryRecvError, sync_channel},
    time::{Duration, Instant},
};

/// How often the list is read again.
const EVERY: Duration = Duration::from_secs(2);

/// How long a failed tmux probe suppresses automatic tmux selection before
/// another probe may retry (so a transient SSH outage recovers after reconnect).
const TMUX_FAILURE_TTL: Duration = Duration::from_secs(30);

type Inventory = Result<Vec<TerminalInfo>, super::Error>;

#[derive(Default)]
struct Listed {
    core: Option<Inventory>,
    sheprd: Option<Inventory>,
    tmux: Option<Inventory>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum TmuxState {
    /// Tmux has not been probed on this host yet, or a prior failure expired.
    #[default]
    Unknown,
    /// Tmux answered a probe or terminal start on this host.
    Available,
    /// A recent tmux probe or terminal start failed on this host. Automatic
    /// selection skips tmux until the failure expires; explicit requests may retry.
    Unavailable,
    /// Tmux cannot run on this build or host transport (structural).
    Unsupported,
}

#[derive(Default)]
pub(super) struct Infos {
    /// Terminals started since the last list was asked for, which a list
    /// already on its way may not name yet.
    fresh: HashSet<TerminalId>,
    known: HashMap<TerminalId, TerminalInfo>,
    last: Option<Instant>,
    /// When the list known was asked for.
    read: Option<Instant>,
    /// Lists read so far.
    lists: u64,
    core_read: Option<Instant>,
    #[cfg(feature = "rex")]
    rex_available: bool,
    #[cfg(feature = "rex")]
    rex_generation: Option<u64>,
    tmux_state: TmuxState,
    tmux_failed_at: Option<Instant>,
    /// The list on its way, and when it was asked for.
    pending: Option<(Instant, Receiver<Listed>)>,
}

impl Infos {
    pub(super) fn get(&self, id: &TerminalId) -> Option<&TerminalInfo> {
        self.known.get(id)
    }

    /// The terminal `id` names: its address, or else its name, as a terminal
    /// found by name is shown under it.
    pub(super) fn named(&self, id: &TerminalId) -> Option<&TerminalInfo> {
        self.get(id).or_else(|| {
            // Only old core saves can hold a name in place of an address.
            if id.is_tmux() || id.is_rex() || id.is_sheprd() {
                return None;
            }
            self.known.values().find(|info| {
                !info.id.is_tmux()
                    && !info.id.is_rex()
                    && !info.id.is_sheprd()
                    && info.name.as_deref() == Some(id.as_str())
            })
        })
    }

    /// How many of the core's terminals run an agent that is working.
    pub(super) fn working(&self) -> u32 {
        let working = self
            .known
            .values()
            .filter(|info| info.agent == sheprd_client::protocol::AgentStatus::Working)
            .count();
        u32::try_from(working).unwrap_or(u32::MAX)
    }

    /// Every terminal the core last reported.
    pub(super) fn all(&self) -> impl Iterator<Item = &TerminalInfo> {
        self.known.values()
    }

    /// Order-independent fingerprint of every reported terminal's title.
    pub(super) fn titles_stamp(&self) -> u64 {
        use std::hash::{DefaultHasher, Hash, Hasher};
        let mut stamp = 0u64;
        for info in self.known.values() {
            let mut hasher = DefaultHasher::new();
            (info.id.as_str(), info.title.as_deref()).hash(&mut hasher);
            stamp = stamp.wrapping_add(hasher.finish());
        }
        stamp
    }

    /// Only records whose labels can be read or modified through herdr-core.
    pub(super) fn core_terminals(&self) -> impl Iterator<Item = &TerminalInfo> {
        self.all()
            .filter(|info| !info.id.is_tmux() && !info.id.is_rex() && !info.id.is_sheprd())
    }

    /// When the list known was asked for; none before the first.
    pub(super) fn read_at(&self) -> Option<Instant> {
        self.read
    }

    pub(super) fn core_read_at(&self) -> Option<Instant> {
        self.core_read
    }

    pub(super) fn tmux_available(&self) -> bool {
        self.tmux_state == TmuxState::Available
    }

    pub(super) fn tmux_state(&self) -> TmuxState {
        if self.tmux_state == TmuxState::Unavailable
            && self
                .tmux_failed_at
                .is_some_and(|at| at.elapsed() >= TMUX_FAILURE_TTL)
        {
            return TmuxState::Unknown;
        }
        self.tmux_state
    }

    pub(super) fn set_tmux_state(&mut self, state: TmuxState) -> bool {
        let was_available = self.tmux_available();
        self.tmux_state = state;
        self.tmux_failed_at = (state == TmuxState::Unavailable).then(Instant::now);
        was_available != self.tmux_available()
    }

    #[cfg(feature = "rex")]
    pub(super) fn rex_available(&self) -> bool {
        self.rex_available
    }

    #[cfg(feature = "rex")]
    pub(super) fn clear_rex_available(&mut self) -> bool {
        let mut changed = std::mem::replace(&mut self.rex_available, false);
        let before = self.known.len();
        self.known.retain(|id, _| !id.is_rex());
        changed |= self.known.len() != before;
        changed
    }

    /// Synchronizes this window's Rex inventory from the app-wide
    /// `RexMirror` snapshot whenever `generation` has advanced.
    #[cfg(feature = "rex")]
    pub(super) fn sync_rex_snapshot(
        &mut self,
        generation: u64,
        latest: Option<(Instant, &[TerminalInfo])>,
    ) -> bool {
        if self.rex_generation == Some(generation) {
            return false;
        }
        self.rex_generation = Some(generation);
        match latest {
            Some((asked, list)) => self.apply_rex_list(list.to_vec(), asked),
            None => self.clear_rex_available(),
        }
    }

    /// Replaces the Rex terminal inventory read from `rex-server` at `asked`.
    #[cfg(feature = "rex")]
    pub(super) fn apply_rex_list(&mut self, list: Vec<TerminalInfo>, asked: Instant) -> bool {
        let mut changed = !self.rex_available;
        self.rex_available = true;
        let mut missing: HashSet<_> = self
            .known
            .keys()
            .filter(|id| id.is_rex())
            .cloned()
            .collect();
        for info in list {
            missing.remove(&info.id);
            changed |= self.known.get(&info.id) != Some(&info);
            self.known.insert(info.id.clone(), info);
        }
        for id in missing.difference(&self.fresh) {
            self.known.remove(id);
            changed = true;
        }
        self.fresh.retain(|id| !id.is_rex());
        self.read = Some(asked);
        self.lists += 1;
        changed
    }

    /// Forgets a previous tmux reachability result once tmux is no longer
    /// being polled for this host, so a closed remote tmux session cannot
    /// leave an unreachable machine appearing online. Keeps unknown
    /// availability separate from a confirmed failure.
    pub(super) fn clear_tmux_available(&mut self) -> bool {
        if self.tmux_state == TmuxState::Available {
            self.tmux_state = TmuxState::Unknown;
            self.tmux_failed_at = None;
            true
        } else {
            false
        }
    }

    /// How many lists have been read; none means nothing is known yet.
    #[cfg(any(target_os = "macos", target_os = "linux", windows, test))]
    pub(super) fn lists(&self) -> u64 {
        self.lists
    }

    /// Applies a fresh authoritative core terminal listing (non-tmux) read at
    /// `asked`, matching [`Self::poll`]'s replacement semantics.
    pub(super) fn apply_core_list(&mut self, list: Vec<TerminalInfo>, asked: Instant) -> bool {
        let mut changed = false;
        self.core_read = Some(asked);
        let mut missing: HashSet<_> = self
            .known
            .keys()
            .filter(|id| !id.is_tmux() && !id.is_rex() && !id.is_sheprd())
            .cloned()
            .collect();
        for info in list {
            missing.remove(&info.id);
            changed |= self.known.get(&info.id) != Some(&info);
            self.known.insert(info.id.clone(), info);
        }
        for id in missing.difference(&self.fresh) {
            self.known.remove(id);
            changed = true;
        }
        self.fresh
            .retain(|id| id.is_tmux() || id.is_rex() || id.is_sheprd());
        self.read = Some(asked);
        self.lists += 1;
        changed
    }

    /// Takes `list` as a finished read would.
    #[cfg(test)]
    pub(super) fn list_for_test(&mut self, list: Vec<TerminalInfo>) {
        self.known = list
            .into_iter()
            .map(|info| (info.id.clone(), info))
            .collect();
        self.read = Some(Instant::now());
        self.core_read = self.read;
        self.lists += 1;
    }

    /// Marks tmux as available or unavailable on this host for tests.
    #[cfg(test)]
    pub(super) fn set_tmux_available_for_test(&mut self, available: bool) {
        self.set_tmux_state(if available {
            TmuxState::Available
        } else {
            TmuxState::Unavailable
        });
    }

    /// Ages a recorded tmux failure past `TMUX_FAILURE_TTL` for tests.
    #[cfg(all(test, feature = "tmux"))]
    pub(super) fn expire_tmux_failure_for_test(&mut self) {
        if self.tmux_state == TmuxState::Unavailable {
            self.tmux_failed_at = Instant::now().checked_sub(TMUX_FAILURE_TTL);
        }
    }

    /// Records a terminal just started, until the next list replaces it,
    /// and hands it back.
    pub(super) fn insert(&mut self, info: TerminalInfo) -> TerminalInfo {
        self.fresh.insert(info.id.clone());
        self.known.insert(info.id.clone(), info.clone());
        info
    }

    pub(super) fn needs_poll(&self, now: Instant) -> bool {
        self.pending.is_some()
            || self
                .last
                .is_none_or(|last| now.duration_since(last) >= EVERY)
    }

    /// Whether a list is on its way.
    #[cfg(all(test, unix))]
    pub(super) fn is_reading(&self) -> bool {
        self.pending.is_some()
    }

    /// Takes a finished read and starts the next when one is due. True when
    /// what is known changed.
    pub(super) fn poll(
        &mut self,
        core: Option<Provider>,
        tmux: Option<Provider>,
        sheprd: Option<Provider>,
        now: Instant,
    ) -> bool {
        let mut changed = false;
        if let Some((asked, pending)) = &self.pending {
            let asked = *asked;
            match pending.try_recv() {
                Ok(listed) => {
                    let mut succeeded = false;
                    #[derive(Clone, Copy, PartialEq, Eq)]
                    enum Bucket {
                        Core,
                        Tmux,
                        Sheprd,
                    }
                    let belongs = |id: &TerminalId, bucket: Bucket| match bucket {
                        Bucket::Core => !id.is_rex() && !id.is_tmux() && !id.is_sheprd(),
                        Bucket::Tmux => id.is_tmux(),
                        Bucket::Sheprd => id.is_sheprd(),
                    };
                    for (bucket, result) in [
                        (Bucket::Core, listed.core),
                        (Bucket::Tmux, listed.tmux),
                        (Bucket::Sheprd, listed.sheprd),
                    ] {
                        if bucket == Bucket::Tmux {
                            if let Some(outcome) = result.as_ref() {
                                let next = if outcome.is_ok() {
                                    TmuxState::Available
                                } else {
                                    TmuxState::Unavailable
                                };
                                changed |= self.set_tmux_state(next);
                            }
                        } else if bucket == Bucket::Core
                            && result.as_ref().is_some_and(Result::is_ok)
                        {
                            self.core_read = Some(asked);
                        }
                        match result {
                            Some(Ok(list)) => {
                                succeeded = true;
                                let mut missing: HashSet<_> = self
                                    .known
                                    .keys()
                                    .filter(|id| belongs(id, bucket))
                                    .cloned()
                                    .collect();
                                for info in list {
                                    missing.remove(&info.id);
                                    changed |= self.known.get(&info.id) != Some(&info);
                                    self.known.insert(info.id.clone(), info);
                                }
                                for id in missing.difference(&self.fresh) {
                                    self.known.remove(id);
                                    changed = true;
                                }
                                self.fresh.retain(|id| !belongs(id, bucket));
                            }
                            Some(Err(error)) => tracing::debug!(%error, "Could not list terminals"),
                            None => {}
                        }
                    }
                    if succeeded {
                        self.read = Some(asked);
                        self.lists += 1;
                    }
                    self.pending = None;
                }
                Err(TryRecvError::Disconnected) => self.pending = None,
                Err(TryRecvError::Empty) => {}
            }
        }
        let due = self
            .last
            .is_none_or(|last| now.duration_since(last) >= EVERY);
        if (core.is_some() || tmux.is_some() || sheprd.is_some()) && self.pending.is_none() && due {
            self.last = Some(now);
            let (send, receive) = sync_channel(1);
            // Where each tmux shell was last seen, so only one that moved is
            // saved again.
            let seen: HashMap<_, _> = self
                .known
                .values()
                .filter(|info| info.id.is_tmux())
                .map(|info| (info.id.clone(), info.cwd.clone()))
                .collect();
            let started = std::thread::Builder::new()
                .name("terminal-inventory".into())
                .spawn(move || {
                    let _ = send.send(Listed {
                        core: core.map(|b| b.terminals()),
                        sheprd: sheprd.map(|b| b.terminals()),
                        tmux: tmux.map(|b| {
                            let listed = b.terminals();
                            if let Ok(list) = &listed {
                                b.keep_folders(list, &seen);
                            }
                            listed
                        }),
                    });
                });
            match started {
                Ok(_) => self.pending = Some((now, receive)),
                Err(error) => tracing::warn!(%error, "Could not start a terminal inventory worker"),
            }
        }
        changed
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests;
