//! The Luau chat rail worker: runs either the bundled `chat-rail` script
//! (`crates/sheprd-gpui/mods/chat-rail/`) or a user's custom `chat_rail` mod
//! from `<config>/sheprd/gpui-mods/<name>/` on a single background thread.
//!
//! Each visible chat pane gets its own sandboxed Luau [`Mod`] instance inside
//! this worker (strictly bounded to [`MAX_PANES`]) so split panes keep
//! independent fold/toggle state while mod authors write a plain
//! `sheprd.mod { watch = { "chat" }, ... }`.

use sheprd_mods::{
    Chat, Data, Effect, Error, Limits, LogLine, Mod, Node, Place, Sources, Stamp, State,
};
use std::{
    collections::{HashMap, HashSet, VecDeque},
    path::PathBuf,
    sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError},
    thread,
    time::{Duration, Instant, SystemTime},
};

const BUNDLED_MANIFEST: &str = include_str!("../../mods/chat-rail/mod.toml");
const BUNDLED_MAIN: &str = include_str!("../../mods/chat-rail/main.luau");

/// Node cap for a full scrolling chat rail (up to 24 rows across sections).
const RAIL_NODE_LIMIT: usize = 1000;
/// Maximum independent chat pane VMs kept alive in one window's worker.
pub(crate) const MAX_PANES: usize = 16;
/// How often a user mod's folder is checked for file edits.
const SCAN: Duration = Duration::from_secs(1);
const MAX_MESSAGES: usize = 32;
const MAX_TIMERS: usize = 32;
const MAX_EFFECTS: usize = 16;
const MAX_LOG: usize = 200;

/// Where the Luau chat rail comes from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum RailSource {
    #[cfg_attr(not(test), allow(dead_code))]
    Builtin,
    Dir(PathBuf),
}

/// An app-side effect requested by a user click inside a pane's Luau rail.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum RailEffect {
    Command(sheprd_commands::Command),
    ChatInspect(String),
    ChatStop(String),
    OpenUrl(String),
    ChatDraftReview(String),
    ChatRefreshReviews,
    ChatTriggerReview,
}

/// What [`ChatRailHost::poll`] drained from the worker.
#[derive(Default)]
pub(crate) struct RailPolled {
    pub(crate) changed: bool,
    pub(crate) effects: Vec<(String, RailEffect)>,
}

/// One pane's latest snapshot and its generation counter.
type PaneOffer = HashMap<String, (u64, Arc<Chat>)>;

/// Pane snapshots for currently visible chats, plus the set of all still-open
/// chat panes whose VMs stay warm in the bounded LRU cache when off-screen.
struct PaneSync {
    visible: PaneOffer,
    live: HashSet<String>,
}

#[derive(Default)]
struct Inbox {
    panes: Option<PaneSync>,
    /// Panes that left `live` since the worker last drained the inbox, kept
    /// separately so an immediate reopen cannot overwrite the close.
    closed: HashSet<String>,
    messages: VecDeque<(String, Data)>,
    reload: bool,
    stopped: bool,
}

/// A pane's tree, with the snapshot it drew and how many of the rail's
/// messages were heard by then.
struct Drawn {
    generation: u64,
    heard: u64,
    tree: Option<Node>,
}

#[derive(Default)]
struct Outbox {
    /// Latest rendered tree per pane.
    trees: HashMap<String, Drawn>,
    /// Panes pruned after closing or eviction.
    removed: Vec<String>,
    /// Why the last `update` or `view` failed; `Some(None)` clears it once a
    /// view succeeds.
    call_error: Option<Option<Error>>,
    /// Why the mod's files last failed to load; only a successful reload
    /// clears it, so a broken save stays visible while the old mod runs on.
    load_error: Option<Option<Error>>,
    log: Vec<LogLine>,
    effects: Vec<(String, RailEffect)>,
}

struct Link {
    inbox: Mutex<Inbox>,
    wake: Condvar,
    outbox: Mutex<Outbox>,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

struct RailHandle {
    link: Arc<Link>,
}

impl RailHandle {
    fn spawn(source: RailSource) -> Result<Self, super::Error> {
        let link = Arc::new(Link {
            inbox: Mutex::new(Inbox {
                reload: true,
                ..Inbox::default()
            }),
            wake: Condvar::new(),
            outbox: Mutex::new(Outbox::default()),
        });
        let worker = Arc::clone(&link);
        thread::Builder::new()
            .name("sheprd-chat-rail".to_owned())
            .spawn(move || RailWorker::new(source, worker).run())
            .map_err(|source| super::Error::Spawn {
                name: "chat-rail".to_owned(),
                source,
            })?;
        Ok(Self { link })
    }

    fn offer(&self, sync: PaneSync, closed: Vec<String>) {
        let mut inbox = lock(&self.link.inbox);
        inbox.closed.extend(closed);
        inbox.panes = Some(sync);
        drop(inbox);
        self.link.wake.notify_one();
    }

    fn send(&self, pane_id: String, msg: Data) -> Result<(), super::Error> {
        let mut inbox = lock(&self.link.inbox);
        if inbox.messages.len() == MAX_MESSAGES {
            return Err(super::Error::Busy("chat-rail".to_owned()));
        }
        inbox.messages.push_back((pane_id, msg));
        drop(inbox);
        self.link.wake.notify_one();
        Ok(())
    }

    fn take(&self) -> Outbox {
        std::mem::take(&mut *lock(&self.link.outbox))
    }
}

impl Drop for RailHandle {
    fn drop(&mut self) {
        lock(&self.link.inbox).stopped = true;
        self.link.wake.notify_one();
    }
}

/// Lightweight stamp for deciding whether a visible chat pane needs its
/// [`Chat`] snapshot rebuilt on this UI tick.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct PaneStamp {
    pub(crate) changes: (u64, u64),
    pub(crate) changed_len: usize,
    pub(crate) tick_sec: u64,
    pub(crate) locale: Option<sheprd_i18n::Locale>,
    pub(crate) reviews_rev: u64,
    /// The checkout's own pull request, which changes with its branch.
    pub(crate) own_pull: Option<String>,
}

/// Window-side coordinator for the Luau chat rail.
#[derive(Default)]
pub(crate) struct ChatRailHost {
    active: Option<(RailSource, RailHandle)>,
    offered: HashMap<String, (u64, Arc<Chat>)>,
    stamps: HashMap<String, PaneStamp>,
    live: HashSet<String>,
    trees: HashMap<String, Option<Node>>,
    pending: HashSet<String>,
    /// Messages sent to the worker, and each pane's latest by its number.
    sent: u64,
    asked: HashMap<String, u64>,
    generation: u64,
    load_error: Option<Error>,
    call_error: Option<Error>,
    log: VecDeque<LogLine>,
}

impl ChatRailHost {
    /// Starts, switches, or stops the worker to match `source`.
    pub(crate) fn sync(&mut self, source: Option<RailSource>) -> bool {
        if self.active.as_ref().map(|(current, _)| current) == source.as_ref() {
            return false;
        }
        self.active = None;
        self.offered.clear();
        self.stamps.clear();
        self.live.clear();
        self.trees.clear();
        self.pending.clear();
        (self.sent, self.asked) = Default::default();
        self.load_error = None;
        self.call_error = None;
        self.log.clear();
        if let Some(source) = source {
            match RailHandle::spawn(source.clone()) {
                Ok(handle) => self.active = Some((source, handle)),
                Err(error) => tracing::warn!(%error, "could not start chat rail worker"),
            }
        }
        true
    }

    /// Offers updated chat snapshots for currently visible chat panes, skipping
    /// snapshot construction and deep comparison whenever a pane's [`PaneStamp`]
    /// is unchanged since the previous tick.
    pub(crate) fn offer_stamped(
        &mut self,
        visible: Vec<(String, PaneStamp)>,
        live: HashSet<String>,
        mut build: impl FnMut(&str) -> Option<Chat>,
    ) {
        let Some((_, handle)) = &self.active else {
            return;
        };
        let visible_ids: HashSet<String> = visible.iter().map(|(pane, _)| pane.clone()).collect();
        let mut live = live;
        live.extend(visible_ids.iter().cloned());
        let closed: Vec<String> = self
            .live
            .iter()
            .filter(|pane| !live.contains(*pane))
            .cloned()
            .collect();
        let mut changed = self.live != live;
        self.live = live;
        let previous_len = self.offered.len();
        self.offered.retain(|pane, _| visible_ids.contains(pane));
        self.stamps.retain(|pane, _| visible_ids.contains(pane));
        self.trees.retain(|pane, _| self.live.contains(pane));
        self.asked.retain(|pane, _| self.live.contains(pane));
        self.pending.retain(|pane| visible_ids.contains(pane));
        if self.offered.len() != previous_len {
            changed = true;
        }
        for (pane, stamp) in visible {
            if self.stamps.get(&pane) == Some(&stamp) && self.offered.contains_key(&pane) {
                continue;
            }
            let Some(chat) = build(&pane) else {
                continue;
            };
            self.stamps.insert(pane.clone(), stamp);
            let same = self
                .offered
                .get(&pane)
                .is_some_and(|(_, prev)| **prev == chat);
            if !same {
                self.generation = self.generation.saturating_add(1);
                self.offered
                    .insert(pane.clone(), (self.generation, Arc::new(chat)));
                self.pending.insert(pane);
                changed = true;
            }
        }
        if changed {
            handle.offer(
                PaneSync {
                    visible: self.offered.clone(),
                    live: self.live.clone(),
                },
                closed,
            );
        }
    }

    /// Offers updated chat snapshots directly (used by unit tests without a
    /// [`SheprdWindow`]).
    #[cfg(test)]
    pub(crate) fn offer(&mut self, panes: HashMap<String, Chat>, live: HashSet<String>) {
        self.stamps.clear();
        let Some((_, handle)) = &self.active else {
            return;
        };
        let mut live = live;
        live.extend(panes.keys().cloned());
        let closed: Vec<String> = self
            .live
            .iter()
            .filter(|pane| !live.contains(*pane))
            .cloned()
            .collect();
        let mut changed = self.live != live;
        self.live = live;
        let previous_len = self.offered.len();
        self.offered.retain(|pane, _| panes.contains_key(pane));
        self.trees.retain(|pane, _| self.live.contains(pane));
        self.asked.retain(|pane, _| self.live.contains(pane));
        self.pending.retain(|pane| panes.contains_key(pane));
        if self.offered.len() != previous_len {
            changed = true;
        }
        for (pane, chat) in panes {
            let same = self
                .offered
                .get(&pane)
                .is_some_and(|(_, prev)| **prev == chat);
            if !same {
                self.generation = self.generation.saturating_add(1);
                self.offered
                    .insert(pane.clone(), (self.generation, Arc::new(chat)));
                self.pending.insert(pane);
                changed = true;
            }
        }
        if changed {
            handle.offer(
                PaneSync {
                    visible: self.offered.clone(),
                    live: self.live.clone(),
                },
                closed,
            );
        }
    }

    /// Queues a click message for `pane_id`'s Luau `update`.
    pub(crate) fn send(&mut self, pane_id: &str, msg: Data) -> Result<(), super::Error> {
        let Some((_, handle)) = &self.active else {
            return Err(super::Error::NotRunning("chat-rail".to_owned()));
        };
        self.pending.insert(pane_id.to_owned());
        handle.send(pane_id.to_owned(), msg)?;
        self.sent += 1;
        self.asked.insert(pane_id.to_owned(), self.sent);
        Ok(())
    }

    /// Whether `pane_id`'s tree was drawn after its latest message.
    pub(crate) fn answered(&self, pane_id: &str) -> bool {
        !self.asked.contains_key(pane_id)
    }

    /// Drains rendered trees, errors, and click effects from the worker.
    pub(crate) fn poll(&mut self) -> RailPolled {
        let Some((_, handle)) = &self.active else {
            return RailPolled::default();
        };
        let outbox = handle.take();
        let mut polled = RailPolled {
            changed: false,
            effects: outbox.effects,
        };
        for pane in outbox.removed {
            if self.trees.remove(&pane).is_some() {
                polled.changed = true;
            }
            self.pending.remove(&pane);
        }
        for (pane, drawn) in outbox.trees {
            let Drawn {
                generation: ack_gen,
                heard,
                tree,
            } = drawn;
            if self.asked.get(&pane).is_some_and(|asked| *asked <= heard) {
                self.asked.remove(&pane);
                polled.changed = true;
            }
            if self.offered.contains_key(&pane) {
                let latest_gen = self.offered.get(&pane).map_or(0, |(g, _)| *g);
                if ack_gen >= latest_gen {
                    self.pending.remove(&pane);
                }
                if self.trees.get(&pane) != Some(&tree) {
                    self.trees.insert(pane, tree);
                    polled.changed = true;
                }
            }
        }
        if let Some(error) = outbox.load_error {
            if self.load_error.as_ref().map(ToString::to_string)
                != error.as_ref().map(ToString::to_string)
            {
                polled.changed = true;
            }
            self.load_error = error;
            if self.load_error.is_some() {
                self.pending.clear();
            }
        }
        if let Some(error) = outbox.call_error {
            if self.call_error.as_ref().map(ToString::to_string)
                != error.as_ref().map(ToString::to_string)
            {
                polled.changed = true;
            }
            self.call_error = error;
            if self.call_error.is_some() {
                self.pending.clear();
            }
        }
        for line in outbox.log {
            if self.log.len() == MAX_LOG {
                self.log.pop_front();
            }
            self.log.push_back(line);
        }
        polled
    }

    /// Latest rendered tree for `pane_id`, or `None` while still loading.
    pub(crate) fn tree(&self, pane_id: &str) -> Option<&Option<Node>> {
        self.trees.get(pane_id)
    }

    /// What is wrong with the rail now: a failed file load first, since a
    /// broken save must stay reported even while the previous mod draws on.
    pub(crate) fn error(&self) -> Option<&Error> {
        self.load_error.as_ref().or(self.call_error.as_ref())
    }

    pub(crate) fn is_pending(&self) -> bool {
        !self.pending.is_empty()
    }

    #[cfg(test)]
    pub(crate) fn log(&self) -> &VecDeque<LogLine> {
        &self.log
    }
}

struct RailWorker {
    source: RailSource,
    link: Arc<Link>,
    sources: Option<Sources>,
    stamp: Option<Stamp>,
    next_scan: Instant,
    panes: HashMap<String, (u64, Arc<Chat>)>,
    mods: HashMap<String, Mod>,
    /// Access sequence per pane so eviction always drops the oldest VM.
    touched: HashMap<String, u64>,
    touch_seq: u64,
    timers: Vec<(Instant, String, Data)>,
    heard: u64,
}

impl RailWorker {
    fn new(source: RailSource, link: Arc<Link>) -> Self {
        Self {
            source,
            link,
            sources: None,
            stamp: None,
            next_scan: Instant::now(),
            panes: HashMap::new(),
            mods: HashMap::new(),
            touched: HashMap::new(),
            touch_seq: 0,
            timers: Vec::new(),
            heard: 0,
        }
    }

    fn run(mut self) {
        loop {
            let mut due = match self.source {
                RailSource::Builtin => None,
                RailSource::Dir(_) => Some(self.next_scan),
            };
            if let Some((at, _, _)) = self.timers.iter().min_by_key(|(at, _, _)| *at) {
                due = Some(due.map_or(*at, |d| d.min(*at)));
            }
            let Some(inbox) = self.wait(due) else {
                return;
            };
            let now = Instant::now();
            let mut dirty_panes: HashSet<String> = HashSet::new();

            if !inbox.closed.is_empty() {
                let mut removed = Vec::new();
                for pane in &inbox.closed {
                    if self.mods.remove(pane).is_some() {
                        removed.push(pane.clone());
                    }
                    self.touched.remove(pane);
                    self.panes.remove(pane);
                }
                self.timers
                    .retain(|(_, pane, _)| !inbox.closed.contains(pane));
                if !removed.is_empty() {
                    lock(&self.link.outbox).removed.extend(removed);
                }
            }

            if let Some(PaneSync { visible, live }) = inbox.panes {
                let mut removed = Vec::new();
                // Drop VMs only when a chat pane closes; off-screen tabs keep
                // their folded/expanded state in the LRU cache up to MAX_PANES.
                self.mods.retain(|pane, _| {
                    let keep = live.contains(pane);
                    if !keep {
                        removed.push(pane.clone());
                    }
                    keep
                });
                self.touched.retain(|pane, _| live.contains(pane));
                self.timers.retain(|(_, pane, _)| live.contains(pane));
                if !removed.is_empty() {
                    lock(&self.link.outbox).removed.extend(removed);
                }
                for (pane, (revision, _chat)) in &visible {
                    self.touch_seq = self.touch_seq.saturating_add(1);
                    self.touched.insert(pane.clone(), self.touch_seq);
                    let changed = !self.mods.contains_key(pane)
                        || self
                            .panes
                            .get(pane)
                            .is_none_or(|(prev_rev, _)| *prev_rev != *revision);
                    if changed {
                        dirty_panes.insert(pane.clone());
                    }
                }
                self.panes = visible;
            }

            let reload_due = match self.source {
                RailSource::Builtin => self.sources.is_none() || inbox.reload,
                RailSource::Dir(_) => inbox.reload || now >= self.next_scan,
            };
            if reload_due {
                if matches!(self.source, RailSource::Dir(_)) {
                    self.next_scan = now + SCAN;
                }
                if self.reload_sources(inbox.reload) {
                    dirty_panes.extend(self.panes.keys().cloned());
                }
            }

            for (pane, msg) in inbox.messages {
                self.heard += 1;
                if self.panes.contains_key(&pane) && self.update_pane(&pane, &msg, true) {
                    dirty_panes.insert(pane);
                }
            }

            let fired: Vec<(String, Data)> = {
                let (due_timers, waiting) = std::mem::take(&mut self.timers)
                    .into_iter()
                    .partition::<Vec<_>, _>(|(at, _, _)| *at <= now);
                self.timers = waiting;
                due_timers
                    .into_iter()
                    .map(|(_, pane, msg)| (pane, msg))
                    .collect()
            };
            for (pane, msg) in fired {
                if self.mods.contains_key(&pane)
                    && self.update_pane(&pane, &msg, false)
                    && self.panes.contains_key(&pane)
                {
                    dirty_panes.insert(pane);
                }
            }

            for pane in dirty_panes {
                self.view_pane(&pane);
            }
        }
    }

    fn wait(&self, due: Option<Instant>) -> Option<Inbox> {
        let mut inbox = lock(&self.link.inbox);
        loop {
            if inbox.stopped {
                return None;
            }
            let due_now = due.is_some_and(|at| Instant::now() >= at);
            if inbox.panes.is_some()
                || !inbox.closed.is_empty()
                || !inbox.messages.is_empty()
                || inbox.reload
                || due_now
            {
                return Some(std::mem::take(&mut *inbox));
            }
            inbox = match due {
                Some(at) => {
                    let wait = at.saturating_duration_since(Instant::now());
                    self.link
                        .wake
                        .wait_timeout(inbox, wait)
                        .unwrap_or_else(PoisonError::into_inner)
                        .0
                }
                None => self
                    .link
                    .wake
                    .wait(inbox)
                    .unwrap_or_else(PoisonError::into_inner),
            };
        }
    }

    fn reload_sources(&mut self, force: bool) -> bool {
        let loaded = match &self.source {
            RailSource::Builtin => {
                if !force && self.sources.is_some() {
                    return false;
                }
                bundled_sources()
            }
            RailSource::Dir(dir) => {
                let stamp = match Stamp::take(dir) {
                    Ok(stamp) => stamp,
                    Err(error) => {
                        lock(&self.link.outbox).load_error = Some(Some(error));
                        return false;
                    }
                };
                if !force && self.stamp.as_ref() == Some(&stamp) {
                    return false;
                }
                self.stamp = Some(stamp);
                Sources::read(dir).and_then(|sources| {
                    if !sources.manifest.places.contains(&Place::ChatRail) {
                        return Err(Error::Manifest {
                            at: "places".to_owned(),
                            problem: sheprd_mods::Problem::Expected {
                                expected: "includes \"chat_rail\"",
                            },
                        });
                    }
                    Ok(sources)
                })
            }
        };
        match loaded {
            Ok(sources) => {
                // Validate by loading once before replacing running pane VMs.
                if let Err(error) = Mod::load(&sources, rail_limits(), SystemTime::now()) {
                    lock(&self.link.outbox).load_error = Some(Some(error));
                    return false;
                }
                self.sources = Some(sources);
                self.mods.clear();
                self.touched.clear();
                self.timers.clear();
                let mut outbox = lock(&self.link.outbox);
                outbox.load_error = Some(None);
                outbox.call_error = Some(None);
                true
            }
            Err(error) => {
                lock(&self.link.outbox).load_error = Some(Some(error));
                false
            }
        }
    }

    fn ensure_mod(&mut self, pane: &str) -> Result<&mut Mod, Error> {
        self.touch_seq = self.touch_seq.saturating_add(1);
        self.touched.insert(pane.to_owned(), self.touch_seq);
        if !self.mods.contains_key(pane) {
            // Strictly enforce MAX_PANES by evicting the least-recently-used
            // off-screen VM first, protecting currently visible panes from
            // eviction before allocating a new sandboxed Luau instance.
            while self.mods.len() >= MAX_PANES {
                let Some(evict) = self
                    .mods
                    .keys()
                    .min_by_key(|key| {
                        (
                            self.panes.contains_key(key.as_str()),
                            self.touched.get(key.as_str()).copied().unwrap_or(0),
                        )
                    })
                    .cloned()
                else {
                    break;
                };
                self.mods.remove(&evict);
                self.touched.remove(&evict);
                self.timers.retain(|(_, p, _)| p != &evict);
                let mut outbox = lock(&self.link.outbox);
                outbox.trees.remove(&evict);
                outbox.removed.push(evict);
            }
            let Some(sources) = &self.sources else {
                return Err(Error::NoMain);
            };
            let module = Mod::load(sources, rail_limits(), SystemTime::now())?;
            self.mods.insert(pane.to_owned(), module);
        }
        self.mods.get_mut(pane).ok_or(Error::NoMain)
    }

    fn update_pane(&mut self, pane: &str, msg: &Data, from_user: bool) -> bool {
        let module = match self.ensure_mod(pane) {
            Ok(module) => module,
            Err(error) => {
                lock(&self.link.outbox).call_error = Some(Some(error));
                return false;
            }
        };
        let result = module.update(msg, SystemTime::now());
        let mut log = module.take_log();
        match result {
            Ok(effects) => {
                let mut out_effects = Vec::new();
                for effect in effects {
                    match effect {
                        Effect::Run(command) if from_user => {
                            out_effects.push(RailEffect::Command(command));
                        }
                        Effect::ChatInspect(call_id) if from_user => {
                            out_effects.push(RailEffect::ChatInspect(call_id));
                        }
                        Effect::ChatStop(call_id) if from_user => {
                            out_effects.push(RailEffect::ChatStop(call_id));
                        }
                        Effect::OpenUrl(url) if from_user => {
                            out_effects.push(RailEffect::OpenUrl(url));
                        }
                        Effect::ChatDraftReview(finding_id) if from_user => {
                            out_effects.push(RailEffect::ChatDraftReview(finding_id));
                        }
                        Effect::ChatRefreshReviews if from_user => {
                            out_effects.push(RailEffect::ChatRefreshReviews);
                        }
                        Effect::ChatTriggerReview if from_user => {
                            out_effects.push(RailEffect::ChatTriggerReview);
                        }
                        Effect::Run(_) => log.push(LogLine {
                            at: SystemTime::now(),
                            text: "sheprd.run ignored: only a click or a palette command may run app commands".to_owned(),
                        }),
                        Effect::ChatInspect(_)
                        | Effect::ChatStop(_)
                        | Effect::OpenUrl(_)
                        | Effect::ChatDraftReview(_)
                        | Effect::ChatRefreshReviews
                        | Effect::ChatTriggerReview => {
                            log.push(LogLine {
                                at: SystemTime::now(),
                                text: "chat effect ignored: only a click or a palette command may run chat actions".to_owned(),
                            });
                        }
                        Effect::Timer { after, msg } if self.timers.len() < MAX_TIMERS => {
                            self.timers
                                .push((Instant::now() + after, pane.to_owned(), msg));
                        }
                        Effect::Timer { .. } => log.push(LogLine {
                            at: SystemTime::now(),
                            text: format!("sheprd.timer ignored: more than {MAX_TIMERS} pending"),
                        }),
                        Effect::Send { .. } => log.push(LogLine {
                            at: SystemTime::now(),
                            text: "sheprd.send ignored: only a component in a chat message has a chat to send to".to_owned(),
                        }),
                    }
                }
                let mut outbox = lock(&self.link.outbox);
                push_log(&mut outbox, log);
                for mapped in out_effects {
                    if outbox.effects.len() >= MAX_EFFECTS {
                        break;
                    }
                    outbox.effects.push((pane.to_owned(), mapped));
                }
                true
            }
            Err(error) => {
                let mut outbox = lock(&self.link.outbox);
                push_log(&mut outbox, log);
                outbox.call_error = Some(Some(error));
                false
            }
        }
    }

    fn view_pane(&mut self, pane: &str) {
        let Some((revision, chat)) = self.panes.get(pane).cloned() else {
            return;
        };
        let module = match self.ensure_mod(pane) {
            Ok(module) => module,
            Err(error) => {
                lock(&self.link.outbox).call_error = Some(Some(error));
                return;
            }
        };
        let state = State {
            chat: Some((*chat).clone()),
            ..State::default()
        };
        let result = module.view(&state, SystemTime::now());
        let log = module.take_log();
        let mut outbox = lock(&self.link.outbox);
        push_log(&mut outbox, log);
        match result {
            Ok(tree) => {
                let drawn = Drawn {
                    generation: revision,
                    heard: self.heard,
                    tree,
                };
                outbox.trees.insert(pane.to_owned(), drawn);
                // Only clear call_error; keep load_error until a save loads cleanly.
                outbox.call_error = Some(None);
            }
            Err(error) => {
                outbox.call_error = Some(Some(error));
            }
        }
    }
}

pub(crate) fn bundled_sources() -> Result<Sources, Error> {
    Sources::new([
        ("mod.toml".to_owned(), BUNDLED_MANIFEST.as_bytes().to_vec()),
        ("main.luau".to_owned(), BUNDLED_MAIN.as_bytes().to_vec()),
    ])
}

pub(crate) fn rail_limits() -> Limits {
    Limits {
        nodes: RAIL_NODE_LIMIT,
        ..Limits::default()
    }
}

fn push_log(outbox: &mut Outbox, lines: Vec<LogLine>) {
    outbox.log.extend(lines);
    let excess = outbox.log.len().saturating_sub(MAX_LOG);
    outbox.log.drain(..excess);
}
