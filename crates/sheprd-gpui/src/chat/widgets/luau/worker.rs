//! The thread every chat's Luau components run on. A [`Mod`] is not `Send`,
//! so each is loaded here and only its trees, results, and errors leave.
//! One thread serves the app: a component only runs when its chat sends it
//! a message or its pending timer fires, and each call is held to tighter
//! chat-component budgets, so they take turns without starving one another.

use super::{Key, Owner};
use sheprd_mods::{Component, Data, Effect, Mod, Node, State};
use std::{
    collections::HashMap,
    sync::{
        OnceLock,
        mpsc::{self, Receiver, RecvTimeoutError, Sender},
    },
    time::{Duration, Instant, SystemTime},
};

/// Components loaded at once across the app; loading another pauses the
/// one loaded longest ago.
pub(super) const MAX_RUNNING: usize = 16;
/// Timers one component may have waiting.
pub(super) const MAX_TIMERS: usize = 1;
/// How long timers may keep a component running, all together, before it
/// needs a click: each run is bounded, but every one can set another off.
const MAX_UNTOUCHED: Duration = Duration::from_secs(5);

pub(super) enum Job {
    /// Loads `source` and draws it, replacing what `owner` ran before.
    Load {
        owner: Owner,
        run: u64,
        source: std::sync::Arc<str>,
        reply: Sender<Outcome>,
    },
    /// Hands a control's message to the component's `update`.
    Message { owner: Owner, msg: Data },
    /// A component left its chat: drops it and its timers.
    Drop { owner: Owner },
    /// A chat went: drops its components.
    Forget { chat: u64 },
}

/// A component's load: where it shows and which load of it this is, so
/// its chat can tell a reload's outcomes from an earlier run's.
pub(super) type Run = (Key, u64);

/// What a component did, for the chat that shows it.
#[derive(Debug)]
pub(super) enum Outcome {
    /// Its view, or why it failed, after `heard` messages.
    Drawn {
        run: Run,
        heard: u64,
        tree: Result<Option<Node>, String>,
    },
    Sent {
        run: Run,
        summary: String,
        data: Data,
    },
    /// Unloaded to make room for another; it runs again when asked.
    Paused(Run),
}

/// The sender to the shared thread, started on first use.
pub(super) fn jobs() -> &'static Sender<Job> {
    static JOBS: OnceLock<Sender<Job>> = OnceLock::new();
    JOBS.get_or_init(|| {
        let (sender, receiver) = mpsc::channel();
        let spawned = std::thread::Builder::new()
            .name("sheprd-chat-luau".into())
            .spawn(move || Worker::default().run(receiver));
        if let Err(error) = spawned {
            // Every load then waits forever; the card says it is starting.
            tracing::warn!(%error, "Cannot start the chat component thread");
        }
        sender
    })
}

struct Running {
    module: Mod,
    reply: Sender<Outcome>,
    timers: Vec<(Instant, Data)>,
    loaded: u64,
    run: u64,
    /// Messages from controls so far.
    heard: u64,
    /// How long it ran since the last click.
    untouched: Duration,
}

#[derive(Default)]
struct Worker {
    running: HashMap<Owner, Running>,
    loads: u64,
}

impl Worker {
    fn run(mut self, jobs: Receiver<Job>) {
        loop {
            let job = match self.next_timer() {
                Some(due) => {
                    match jobs.recv_timeout(due.saturating_duration_since(Instant::now())) {
                        Ok(job) => Some(job),
                        Err(RecvTimeoutError::Timeout) => None,
                        Err(RecvTimeoutError::Disconnected) => return,
                    }
                }
                None => match jobs.recv() {
                    Ok(job) => Some(job),
                    Err(_) => return,
                },
            };
            match job {
                Some(Job::Load {
                    owner,
                    run,
                    source,
                    reply,
                }) => self.load((owner, run), &source, reply),
                Some(Job::Message { owner, msg }) => self.update(&owner, &msg, true),
                Some(Job::Drop { owner }) => {
                    self.running.remove(&owner);
                }
                Some(Job::Forget { chat }) => self.running.retain(|owner, _| owner.chat != chat),
                None => {}
            }
            self.fire_timers();
        }
    }

    fn next_timer(&self) -> Option<Instant> {
        self.running
            .values()
            .flat_map(|running| running.timers.iter().map(|(due, _)| *due))
            .min()
    }

    fn fire_timers(&mut self) {
        let now = Instant::now();
        let due: Vec<(Owner, Data)> = self
            .running
            .iter_mut()
            .flat_map(|(owner, running)| {
                let (fired, waiting) = std::mem::take(&mut running.timers)
                    .into_iter()
                    .partition::<Vec<_>, _>(|(at, _)| *at <= now);
                running.timers = waiting;
                fired.into_iter().map(|(_, msg)| (*owner, msg))
            })
            .collect();
        for (owner, msg) in due {
            let Some(running) = self.running.get(&owner) else {
                continue;
            };
            // It keeps what it drew; a click lets its timers run again.
            if running.untouched >= MAX_UNTOUCHED {
                continue;
            }
            let started = Instant::now();
            self.update(&owner, &msg, false);
            if let Some(running) = self.running.get_mut(&owner) {
                running.untouched += started.elapsed();
            }
        }
    }

    fn load(&mut self, (owner, run): (Owner, u64), source: &str, reply: Sender<Outcome>) {
        self.running.remove(&owner);
        if self.running.len() >= MAX_RUNNING
            && let Some(oldest) = self
                .running
                .iter()
                .min_by_key(|(_, running)| running.loaded)
                .map(|(owner, _)| *owner)
            && let Some(paused) = self.running.remove(&oldest)
        {
            let _ = paused.reply.send(Outcome::Paused((oldest.key, paused.run)));
        }
        let now = SystemTime::now();
        match Component::load(source, now) {
            Ok(Component { module, tree }) => {
                let _ = reply.send(Outcome::Drawn {
                    run: (owner.key, run),
                    heard: 0,
                    tree: Ok(tree),
                });
                self.loads += 1;
                self.running.insert(
                    owner,
                    Running {
                        module,
                        reply,
                        timers: Vec::new(),
                        loaded: self.loads,
                        run,
                        heard: 0,
                        untouched: Duration::ZERO,
                    },
                );
            }
            Err(error) => {
                let _ = reply.send(Outcome::Drawn {
                    run: (owner.key, run),
                    heard: 0,
                    tree: Err(error.to_string()),
                });
            }
        }
    }

    /// Runs `update` with `msg`; `from_user` when a click in the chat sent
    /// it rather than a timer.
    fn update(&mut self, owner: &Owner, msg: &Data, from_user: bool) {
        let Some(running) = self.running.get_mut(owner) else {
            return;
        };
        let now = SystemTime::now();
        let run = (owner.key, running.run);
        if from_user {
            running.heard += 1;
            running.untouched = Duration::ZERO;
        }
        let heard = running.heard;
        let effects = match running.module.update(msg, now) {
            Ok(effects) => effects,
            Err(error) => {
                running.timers.clear();
                let tree = Err(error.to_string());
                let _ = running.reply.send(Outcome::Drawn { run, heard, tree });
                return;
            }
        };
        let mut sent = false;
        for effect in effects {
            match effect {
                Effect::Timer { after, msg } if running.timers.len() < MAX_TIMERS => {
                    running.timers.push((Instant::now() + after, msg));
                }
                // Only a click sends, so a timer cannot fill the message
                // box or take the keyboard while the person is elsewhere.
                // One result per click: a newer one would only bury it.
                Effect::Send { summary, data } if from_user && !sent => {
                    sent = true;
                    let sent = Outcome::Sent { run, summary, data };
                    let _ = running.reply.send(sent);
                }
                // A component only draws in its message: it cannot run the
                // app's commands or act on the chat, and its spare timers
                // are dropped.
                Effect::Run(_)
                | Effect::ChatInspect(_)
                | Effect::ChatStop(_)
                | Effect::OpenUrl(_)
                | Effect::ChatDraftReview(_)
                | Effect::ChatRefreshReviews
                | Effect::ChatTriggerReview
                | Effect::Timer { .. }
                | Effect::Send { .. } => {}
            }
        }
        let tree = running
            .module
            .view(&State::default(), now)
            .map_err(|error| error.to_string());
        if tree.is_err() {
            running.timers.clear();
        }
        let _ = running.reply.send(Outcome::Drawn { run, heard, tree });
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use sheprd_chat_protocol::EntryId;

    #[test]
    fn timers_stop_once_they_ran_a_component_for_long_enough() {
        // i18n: data
        let source = r#"
            local ui = require("@sheprd/ui")
            return sheprd.mod {
              init = function() return { n = 0 } end,
              update = function(state) state.n += 1 return state, { sheprd.timer(1, "tick") } end,
              view = function(state) return ui.text(tostring(state.n)) end,
            }"#;
        let owner = Owner {
            chat: 0,
            key: (EntryId(1), 0),
        };
        let mut worker = Worker::default();
        let (reply, outcomes) = mpsc::channel();
        worker.load((owner, 1), source, reply);
        // Fires its timer now, as if it had run for `untouched` already.
        let tick = |worker: &mut Worker, untouched| {
            let running = worker.running.get_mut(&owner).unwrap();
            running.untouched = untouched;
            for (due, _) in &mut running.timers {
                *due = Instant::now();
            }
            outcomes.try_iter().for_each(drop);
            worker.fire_timers();
            outcomes.try_iter().count()
        };
        worker.update(&owner, &Data::from("go"), true);
        assert_eq!(tick(&mut worker, Duration::ZERO), 1);
        assert!(worker.running[&owner].untouched > Duration::ZERO);
        assert_eq!(tick(&mut worker, MAX_UNTOUCHED), 0);
        assert!(worker.running[&owner].timers.is_empty());
        worker.update(&owner, &Data::from("go"), true);
        assert_eq!(worker.running[&owner].untouched, Duration::ZERO);
        assert_eq!(tick(&mut worker, Duration::ZERO), 1, "a click starts over");
    }
}
