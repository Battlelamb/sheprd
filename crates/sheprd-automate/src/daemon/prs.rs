//! The daemon's side of `sheprd.on_pr`: once a minute, where the open pull
//! requests of each watched repository stand on GitHub, and a run for those
//! that reached a trigger's state. GitHub is asked on a thread of its own, so
//! a slow answer never holds up the schedules.

use super::Daemon;
use crate::{
    pr_gate::MAX_PASSES,
    pr_watch::{self, Answers, Looked},
    runner::{self, candidate_repos},
    steps::Error,
    store::PrTrigger,
};
use sheprd_automation::{
    PrEvent, PrScope, Schedule, TriggerPlan,
    report::{InputKind, Reason, RunInput},
};
use sheprd_core_client::agent::Until;
use std::{
    collections::{BTreeSet, HashMap, HashSet},
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc::{self, TryRecvError},
    },
    thread,
    time::{Duration, Instant},
};

/// How often GitHub is asked about each repository.
const POLL_SECONDS: i64 = 60;
/// The longest wait between two questions about a repository whose answers
/// fail, such as one that is not on GitHub or past the rate limit.
const BACKOFF_SECONDS: i64 = 15 * 60;
/// How long one poll, over every repository, may take.
const POLL_LIMIT: Duration = Duration::from_secs(120);

type Answer = Result<Answers, Error>;

/// When GitHub is asked next, and the question under way.
#[derive(Default)]
pub(super) struct Polls {
    next: i64,
    asking: Option<Asking>,
    /// The triggers active ever since that question was asked. One that was
    /// off meanwhile must not take what was read before it was back.
    asked: HashSet<(String, usize)>,
    failing: HashMap<PathBuf, Failing>,
    /// The last failure to list agents, logged once.
    agents_error: Option<String>,
}

#[cfg(all(test, unix))]
impl Polls {
    pub(super) fn is_asking(&self) -> bool {
        self.asking.is_some()
    }
}

struct Asking {
    answer: mpsc::Receiver<Answer>,
    stop: Arc<AtomicBool>,
}

impl Drop for Asking {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

/// A repository whose last answer was an error.
struct Failing {
    wait: i64,
    until: i64,
    error: String,
}

/// One active `on_pr` trigger.
struct Wanted {
    path: String,
    index: usize,
    on: PrEvent,
    prs: PrScope,
    batch: bool,
    repo: Option<PathBuf>,
}

impl Daemon<'_> {
    /// Takes GitHub's answer once it is there, and asks again when due.
    pub(super) fn watch_prs(&mut self, paused_all: bool, now: i64) {
        // On every tick, so that a pause between two polls is seen.
        let wanted = self.pr_triggers(paused_all);
        self.pr_polls.asked.retain(|(path, index)| {
            wanted
                .iter()
                .any(|trigger| trigger.path == *path && trigger.index == *index)
        });
        let answered = self
            .pr_polls
            .asking
            .as_ref()
            .map(|asking| asking.answer.try_recv());
        match answered {
            Some(Err(TryRecvError::Empty)) => return,
            Some(Ok(answer)) => {
                self.pr_polls.asking = None;
                self.take_prs(answer, &wanted, now);
            }
            Some(Err(TryRecvError::Disconnected)) => self.pr_polls.asking = None,
            None => {}
        }
        if now < self.pr_polls.next {
            return;
        }
        self.pr_polls.next = now + POLL_SECONDS;
        self.ask_prs(&wanted, now);
    }

    fn ask_prs(&mut self, wanted: &[Wanted], now: i64) {
        let repos = wanted
            .iter()
            .flat_map(|trigger| candidate_repos(&self.store, trigger.repo.as_deref()))
            .collect::<BTreeSet<_>>();
        let failing = &mut self.pr_polls.failing;
        failing.retain(|repo, _| repos.contains(repo));
        let repos = repos
            .into_iter()
            .filter(|repo| failing.get(repo).is_none_or(|failing| failing.until <= now))
            .collect::<Vec<_>>();
        if repos.is_empty() {
            return;
        }
        let with_agents = wanted
            .iter()
            .any(|trigger| trigger.prs == PrScope::WithAgent);
        self.pr_polls.asked = wanted
            .iter()
            .map(|trigger| (trigger.path.clone(), trigger.index))
            .collect();
        let stop = Arc::new(AtomicBool::new(false));
        let (sender, answer) = mpsc::channel();
        self.pr_polls.asking = Some(Asking {
            answer,
            stop: stop.clone(),
        });
        let (drive, gh) = (self.drive.clone(), self.settings.gh.clone());
        thread::spawn(move || {
            let deadline = Instant::now() + POLL_LIMIT;
            let until = Until {
                deadline,
                stop: &stop,
            };
            let drive = drive.bounded(stop.clone(), deadline);
            let _ = sender.send(pr_watch::look(
                &repos,
                gh.as_deref(),
                &drive,
                with_agents,
                until,
            ));
        });
    }

    /// Starts the triggers whose pull requests reached their state.
    fn take_prs(&mut self, answer: Answer, wanted: &[Wanted], now: i64) {
        let answer = match answer {
            Ok(answer) => {
                self.pr_polls.agents_error = None;
                answer
            }
            Err(error) => {
                let error = error.to_string();
                if self.pr_polls.agents_error.as_ref() != Some(&error) {
                    self.log
                        .warn(format!("on_pr: could not list the agents: {error}"));
                    self.pr_polls.agents_error = Some(error);
                }
                return;
            }
        };
        let mut looked = Vec::new();
        for (repos, answer) in answer {
            match answer {
                Ok(found) => {
                    for repo in &repos {
                        self.pr_polls.failing.remove(repo);
                    }
                    looked.push((repos, found));
                }
                Err(error) => {
                    let error = error.to_string();
                    for repo in repos {
                        self.back_off(repo, &error, now);
                    }
                }
            }
        }
        for trigger in wanted {
            let key = (trigger.path.clone(), trigger.index);
            if !self.pr_polls.asked.contains(&key) {
                continue;
            }
            if let Err(error) = self.fire_prs(trigger, &looked, now) {
                self.log.warn(format!("on_pr: {}: {error}", trigger.path));
            }
        }
    }

    /// Waits twice as long before asking about `repo` again, and logs its
    /// error when it is a new one.
    fn back_off(&mut self, repo: PathBuf, error: &str, now: i64) {
        let last = self.pr_polls.failing.get(&repo);
        let wait = last.map_or(POLL_SECONDS, |last| (last.wait * 2).min(BACKOFF_SECONDS));
        if last.is_none_or(|last| last.error != error) {
            self.log.warn(format!(
                "on_pr: could not read the pull requests of {}: {error}",
                repo.display()
            ));
        }
        self.pr_polls.failing.insert(
            repo,
            Failing {
                wait,
                until: now + wait,
                error: error.to_owned(),
            },
        );
    }

    /// Starts `trigger` on the pull requests of `looked` that are in its
    /// state and whose commit it has not fired on.
    fn fire_prs(
        &mut self,
        trigger: &Wanted,
        looked: &[(Vec<PathBuf>, Looked)],
        now: i64,
    ) -> crate::Result<()> {
        let key = PrTrigger {
            script: &trigger.path,
            index: trigger.index,
            on: trigger.on,
        };
        let own = candidate_repos(&self.store, trigger.repo.as_deref());
        let limit = self.pr_limit(trigger);
        let mut items = Vec::new();
        let mut fired = Vec::new();
        for (repos, looked) in looked {
            let repos = repos
                .iter()
                .filter(|repo| own.contains(repo))
                .collect::<Vec<_>>();
            if repos.is_empty() {
                continue;
            }
            if !self.store.watches_prs(key, &looked.slug)? {
                let already = looked
                    .in_state(trigger.on)
                    .map(|found| (found.pr.number, found.pr.head_sha.as_str()))
                    .collect::<Vec<_>>();
                self.store
                    .start_pr_watch(key, &looked.slug, &already, now)?;
                continue;
            }
            for found in looked.in_state(trigger.on) {
                let (number, head) = (found.pr.number, found.pr.head_sha.as_str());
                if items.len() < limit
                    && let Some(item) = found.item(&repos, trigger.prs)
                    && !self.store.fired_pr(key, &looked.slug, number, head)?
                {
                    items.push(item);
                    fired.push((looked.slug.as_str(), number, head));
                }
            }
        }
        // A run of the script still going keeps them for a later poll.
        if items.is_empty() || self.live.contains_key(&trigger.path) {
            return Ok(());
        }
        // Recorded before the run starts: it puts back those it cannot get to,
        // which must not be recorded after that.
        for (slug, number, head) in &fired {
            self.store.record_fired_pr(key, slug, *number, head, now)?;
        }
        self.start(
            &trigger.path,
            trigger.index,
            Reason::PullRequest,
            None,
            Some(RunInput::new(InputKind::Pr, items)),
        );
        if !self.live.contains_key(&trigger.path) {
            for (slug, number, _) in &fired {
                self.store.forget_fired_pr(key, slug, *number)?;
            }
        }
        Ok(())
    }

    /// The `on_pr` triggers of approved, active scripts. One that is not
    /// stops watching: what happens meanwhile never fires.
    fn pr_triggers(&self, paused_all: bool) -> Vec<Wanted> {
        let mut wanted = Vec::new();
        for (path, script) in &self.loaded {
            let triggers = script
                .plan
                .triggers
                .iter()
                .enumerate()
                .filter_map(|(index, trigger)| match trigger.schedule {
                    Schedule::PullRequest { on, prs } => Some(Wanted {
                        path: path.clone(),
                        index,
                        on,
                        prs,
                        batch: trigger.batch,
                        repo: script.repo.clone(),
                    }),
                    _ => None,
                })
                .collect::<Vec<_>>();
            if triggers.is_empty() {
                continue;
            }
            let approved = self.store.approved_hash(path).ok().flatten().as_deref()
                == Some(script.fingerprint.hash.as_str());
            let active = !paused_all
                && approved
                && self
                    .store
                    .switch(path)
                    .is_ok_and(|switch| !switch.paused && !switch.disabled);
            if active {
                wanted.extend(triggers);
            } else if let Err(error) = self.store.stop_pr_watch(path) {
                self.log.warn(format!("on_pr: {path}: {error}"));
            }
        }
        wanted
    }

    /// The most pull requests a run of `trigger` may take now: no more than
    /// the caps let it start or prompt agents for, so a burst of failures is
    /// spread over several runs. None while the host has no room for one; they
    /// wait for a later poll.
    fn pr_limit(&self, trigger: &Wanted) -> usize {
        let Some(script) = self.loaded.get(&trigger.path) else {
            return 0;
        };
        let each = script
            .plan
            .triggers
            .get(trigger.index)
            .map_or(0, TriggerPlan::most_agent_steps);
        if each == 0 {
            return MAX_PASSES;
        }
        let count = |cap: u32| usize::try_from(cap).unwrap_or(usize::MAX);
        let per_run = count(script.plan.caps.agents_per_run);
        let room = runner::room(
            &self.store,
            &self.settings,
            &self.slots,
            &script.plan,
            &trigger.path,
        );
        passes_for(
            each,
            per_run,
            count(self.settings.caps.max_agents),
            room,
            trigger.batch,
        )
    }
}

/// How many passes of `each` agent steps fit `per_run` agents a run and the
/// `room` left of the host's `host`. A pass the caps can never fit still runs
/// once nothing else does, so that its run says which cap it reached.
fn passes_for(each: usize, per_run: usize, host: usize, room: usize, batch: bool) -> usize {
    let most = per_run.min(host);
    if room < each.min(most) {
        return 0;
    }
    if batch {
        return MAX_PASSES;
    }
    (per_run.min(room) / each).clamp(1, MAX_PASSES)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_run_takes_what_the_caps_have_room_for() {
        assert_eq!(passes_for(1, 4, 3, 3, false), 3);
        assert_eq!(passes_for(1, 4, 3, 1, false), 1);
        assert_eq!(passes_for(2, 4, 10, 10, false), 2);
        // No room now: they wait, as a batch does.
        assert_eq!(passes_for(1, 4, 3, 0, false), 0);
        assert_eq!(passes_for(2, 4, 3, 1, true), 0);
        assert_eq!(passes_for(1, 1, 3, 1, true), MAX_PASSES);
        // Caps no pass fits: one runs and says so.
        assert_eq!(passes_for(1, 0, 3, 3, false), 1);
        assert_eq!(passes_for(2, 1, 3, 1, false), 1);
    }
}
