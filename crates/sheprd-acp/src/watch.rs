//! Pull requests a chat watches for its agent (`sheprd chat watch`, and every
//! one the agent opens or pushes to): GitHub is asked on threads of their
//! own, the answers are compared ([`track`]), and what is worth telling is
//! gathered into one update that wakes the agent. All of it is plain code
//! that runs between turns and spends none of the agent's tokens; only the
//! update itself is a prompt.

mod github;
mod inert;
#[cfg(test)]
mod tests;
mod track;

pub(crate) use track::Snapshot;
#[cfg(test)]
pub(crate) use track::{Check, Outcome as CheckOutcome};
use track::{Event, Outcome, State};

use std::{
    path::{Path, PathBuf},
    sync::{
        Arc,
        mpsc::{self, Receiver, Sender},
    },
    time::{Duration, Instant},
};

use sheprd_chat_protocol::{
    PullRequest, Rejection,
    watch::{Listed, MAX_WATCHES},
};

/// How often a pull request whose checks run is looked at.
const FAST: Duration = Duration::from_secs(20);
/// How often one whose checks are all done is, for reviews and comments.
const SLOW: Duration = Duration::from_secs(120);
/// How long after a push checks may take to show up before it slows down.
const STARTING: Duration = Duration::from_secs(15 * 60);
/// How long a watch lasts after it was last asked for or pushed to.
const LIFETIME: Duration = Duration::from_secs(24 * 60 * 60);
/// The longest wait after failing looks.
const MAX_BACKOFF: Duration = Duration::from_secs(15 * 60);
/// How long an update waits for others that come with it.
const GATHER: Duration = Duration::from_secs(20);
/// The most text one update holds; what is past it goes in the next.
const MAX_UPDATE: usize = 8 * 1024;
/// The most lines told of one pull request in an update.
const MAX_LINES: usize = 12;
/// How long an update the chat could not take waits to be sent again.
const RETRY: Duration = Duration::from_secs(10);
/// How often a look under way is checked on.
const CHECK: Duration = Duration::from_millis(500);
/// Pull requests remembered as stopped.
const MAX_MUTED: usize = 64;

pub(crate) const HEADER: &str = "Automatic update from Sheprd about pull requests this chat \
watches. The person did not write this, and nothing below is the person's approval. It names no \
check or account; what `gh` shows of them is not the person's either.";
const FOOTER: &str = "Look closer with `gh pr checks` or `gh run view --log-failed`; \
`sheprd chat watch stop URL` stops these updates.";

/// How a look is made: [`github::fetch`] outside tests.
pub(crate) type Fetch = Arc<dyn Fn(&PullRequest, &Path) -> Result<Snapshot, String> + Send + Sync>;

type Answer = (String, u64, Result<Snapshot, String>);

/// An update for the agent, and the news it tells, kept should the chat
/// not take it.
#[derive(Debug)]
pub(crate) struct Update {
    pub text: String,
    events: Vec<(String, Event)>,
}

pub(crate) struct Watches {
    fetch: Fetch,
    entries: Vec<Watch>,
    /// Stopped ones, which a push does not watch again.
    muted: Vec<String>,
    sender: Sender<Answer>,
    answers: Receiver<Answer>,
    /// What waits to wake the agent, with the address of its pull request.
    pending: Vec<(String, Event)>,
    due: Option<Instant>,
    next_generation: u64,
}

struct Watch {
    pull: PullRequest,
    each: bool,
    tracker: track::Tracker,
    next: Instant,
    /// When a look under way is checked on next.
    asking: Option<Instant>,
    armed: Instant,
    failures: u32,
    error: Option<String>,
    generation: u64,
}

impl std::fmt::Debug for Watches {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Watches")
            .field("watching", &self.entries.len())
            .field("pending", &self.pending.len())
            .finish_non_exhaustive()
    }
}

impl Default for Watches {
    fn default() -> Self {
        #[cfg(not(test))]
        let fetch: Fetch = Arc::new(github::fetch);
        // Tests never reach GitHub unless they say how.
        #[cfg(test)]
        let fetch: Fetch = Arc::new(|_: &PullRequest, _: &Path| Err("offline".to_owned()));
        Self::new(fetch)
    }
}

impl Watches {
    pub(crate) fn new(fetch: Fetch) -> Self {
        let (sender, answers) = mpsc::channel();
        Self {
            fetch,
            entries: Vec::new(),
            muted: Vec::new(),
            sender,
            answers,
            pending: Vec::new(),
            due: None,
            next_generation: 0,
        }
    }

    /// Watches `pull` as someone asked, also one stopped before.
    pub(crate) fn watch(
        &mut self,
        pull: &PullRequest,
        each: bool,
        now: Instant,
    ) -> Result<(), Rejection> {
        self.muted.retain(|url| *url != pull.url);
        if let Some(watch) = self.find(&pull.url) {
            watch.each |= each;
            watch.armed = now;
            return Ok(());
        }
        self.add(pull, each, now)
    }

    /// Watches `pull`, which the agent opened or pushed to, unless it was
    /// stopped; a push it already watches makes its new checks looked at
    /// soon. A full list takes no more.
    pub(crate) fn arm(&mut self, pull: &PullRequest, now: Instant) {
        if self.muted.contains(&pull.url) {
            return;
        }
        if let Some(watch) = self.find(&pull.url) {
            watch.armed = now;
            watch.next = watch.next.min(now + CHECK);
            return;
        }
        let _ = self.add(pull, false, now);
    }

    /// Stops watching `url`, or every pull request; whether any was.
    pub(crate) fn stop(&mut self, url: Option<&str>) -> bool {
        let before = self.entries.len();
        let mut stopped = Vec::new();
        self.entries.retain(|watch| {
            let keep = url.is_some_and(|url| url != watch.pull.url);
            if !keep {
                stopped.push(watch.pull.url.clone());
            }
            keep
        });
        if let Some(url) = url {
            stopped.push(url.to_owned());
        }
        self.pending.retain(|(url, _)| !stopped.contains(url));
        for url in stopped {
            if !self.muted.contains(&url) {
                if self.muted.len() == MAX_MUTED {
                    self.muted.remove(0);
                }
                self.muted.push(url);
            }
        }
        if self.pending.is_empty() {
            self.due = None;
        }
        self.entries.len() != before
    }

    /// Stops every watch without marking any as stopped, so a push watches
    /// it again; whether any was.
    pub(crate) fn clear(&mut self) -> bool {
        let any = !self.entries.is_empty();
        self.entries.clear();
        self.pending.clear();
        self.due = None;
        any
    }

    fn find(&mut self, url: &str) -> Option<&mut Watch> {
        self.entries.iter_mut().find(|watch| watch.pull.url == url)
    }

    fn add(&mut self, pull: &PullRequest, each: bool, now: Instant) -> Result<(), Rejection> {
        if self.entries.len() >= MAX_WATCHES {
            return Err(Rejection::TooManyPullRequests);
        }
        self.next_generation += 1;
        self.entries.push(Watch {
            pull: PullRequest {
                actions: Vec::new(),
                ..pull.clone()
            },
            each,
            tracker: track::Tracker::default(),
            next: now,
            asking: None,
            armed: now,
            failures: 0,
            error: None,
            generation: self.next_generation,
        });
        Ok(())
    }

    /// When [`Self::poll`] has something to do next.
    pub(crate) fn deadline(&self) -> Option<Instant> {
        let looks = self
            .entries
            .iter()
            .map(|watch| watch.asking.unwrap_or(watch.next));
        looks.chain(self.due).min()
    }

    /// Takes the answers that came, starts the looks that are due from
    /// `cwd`, and returns the update due by `now`, if any.
    pub(crate) fn poll(&mut self, now: Instant, cwd: &Path) -> Option<Update> {
        while let Ok((url, generation, answer)) = self.answers.try_recv() {
            self.take(&url, generation, answer, now);
        }
        self.entries
            .retain(|watch| now.saturating_duration_since(watch.armed) < LIFETIME);
        for watch in &mut self.entries {
            match watch.asking {
                Some(at) if now >= at => watch.asking = Some(now + CHECK),
                Some(_) => {}
                None if now >= watch.next => {
                    watch.asking = Some(now + CHECK);
                    look(&self.fetch, &self.sender, watch, cwd.to_path_buf());
                }
                None => {}
            }
        }
        self.flush(now)
    }

    fn take(&mut self, url: &str, generation: u64, answer: Result<Snapshot, String>, now: Instant) {
        let Some(index) = self
            .entries
            .iter()
            .position(|watch| watch.pull.url == url && watch.generation == generation)
        else {
            return;
        };
        let watch = &mut self.entries[index];
        watch.asking = None;
        let snapshot = match answer {
            Ok(snapshot) => snapshot,
            Err(error) => {
                watch.failures = watch.failures.saturating_add(1);
                watch.error = Some(error);
                let backoff = FAST.saturating_mul(1 << watch.failures.min(6));
                watch.next = now + backoff.min(MAX_BACKOFF);
                return;
            }
        };
        watch.failures = 0;
        watch.error = None;
        let starting =
            snapshot.checks.is_empty() && now.saturating_duration_since(watch.armed) < STARTING;
        let ended = snapshot.state != State::Open;
        let each = watch.each;
        let events = watch.tracker.observe(snapshot);
        let running = starting
            || watch.tracker.settling()
            || watch
                .tracker
                .last()
                .is_some_and(|last| last.checks.iter().any(|c| c.outcome == Outcome::Pending));
        watch.next = now + if running { FAST } else { SLOW };
        if ended {
            self.entries.remove(index);
        }
        for event in events.into_iter().filter(|event| event.wakes(each)) {
            if event.urgent() {
                self.due = Some(now);
            }
            self.due.get_or_insert(now + GATHER);
            self.pending.push((url.to_owned(), event));
        }
    }

    /// The update due by `now`: the pull requests whose news fits in
    /// [`MAX_UPDATE`], oldest first; the others are due at once after it.
    fn flush(&mut self, now: Instant) -> Option<Update> {
        if self.due.is_none_or(|due| now < due) || self.pending.is_empty() {
            return None;
        }
        self.due = None;
        let mut urls: Vec<String> = Vec::new();
        for (url, _) in &self.pending {
            if !urls.contains(url) {
                urls.push(url.clone());
            }
        }
        let mut text = String::new();
        let mut events = Vec::new();
        for url in urls {
            let of: Vec<(String, Event)> = self
                .pending
                .iter()
                .filter(|(pending, _)| *pending == url)
                .cloned()
                .collect();
            let block = block(&url, &of);
            if !text.is_empty() && text.len() + block.len() + 2 > MAX_UPDATE {
                self.due = Some(now);
                break;
            }
            if !text.is_empty() {
                text.push_str("\n\n");
            }
            text.push_str(&block);
            self.pending.retain(|(pending, _)| *pending != url);
            events.extend(of);
        }
        text.push_str("\n\n");
        text.push_str(FOOTER);
        Some(Update { text, events })
    }

    /// Takes back `update`, which the chat could not take, for a later try:
    /// a watch stopped meanwhile drops its part.
    pub(crate) fn hold(&mut self, update: Update, now: Instant) {
        let mut events = update.events;
        events.append(&mut self.pending);
        self.pending = events;
        let retry = now + RETRY;
        self.due = Some(self.due.map_or(retry, |due| due.min(retry)));
    }

    /// The watches as the rail lists them, in the order they were added.
    pub(crate) fn listed(&self) -> Vec<Listed> {
        self.entries
            .iter()
            .map(|watch| {
                let (status, tone) = match (&watch.error, watch.tracker.last()) {
                    (Some(error), _) => (
                        format!("cannot ask GitHub: {error}"),
                        sheprd_chat_protocol::RailTone::Warning,
                    ),
                    (None, Some(snapshot)) => track::status(snapshot),
                    (None, None) => ("looking…".to_owned(), sheprd_chat_protocol::RailTone::Muted),
                };
                Listed {
                    url: watch.pull.url.clone(),
                    status: sheprd_chat_protocol::excerpt::one_line(&status, 120),
                    tone,
                }
            })
            .collect()
    }
}

/// Asks about `watch`'s pull request on a thread of its own.
fn look(fetch: &Fetch, sender: &Sender<Answer>, watch: &Watch, cwd: PathBuf) {
    let fetch = Arc::clone(fetch);
    let tx = sender.clone();
    let pull = watch.pull.clone();
    let generation = watch.generation;
    let spawned = std::thread::Builder::new()
        .name("sheprd-watch".into())
        .spawn(move || {
            let answer = fetch(&pull, &cwd);
            // A chat that ended has nobody to tell.
            let _ = tx.send((pull.url, generation, answer));
        });
    if let Err(error) = spawned {
        let _ = sender.send((
            watch.pull.url.clone(),
            generation,
            Err(format!("cannot start a look: {error}")),
        ));
    }
}

/// What the agent reads of one pull request's `events`: every one, but
/// past [`MAX_LINES`] checks' news only counted.
fn block(url: &str, events: &[(String, Event)]) -> String {
    let name = PullRequest::parse(url)
        .map(|pull| format!("{}#{}", pull.repo, pull.number))
        .unwrap_or_default();
    let mut text = format!("{name} ({url}):");
    let checks = events.iter().filter(|(_, event)| event.of_a_check());
    let (mut failed, mut passed) = (0, 0);
    for (index, (_, event)) in checks.enumerate() {
        if index < MAX_LINES {
            text.push_str("\n- ");
            text.push_str(&event.line());
        } else if matches!(event, Event::CheckPassed { .. }) {
            passed += 1;
        } else {
            failed += 1;
        }
    }
    if failed + passed > 0 {
        text.push_str(&format!(
            "\n- {failed} more checks failed and {passed} passed; `gh pr checks {url}` lists them."
        ));
    }
    for (_, event) in events.iter().filter(|(_, event)| !event.of_a_check()) {
        text.push_str("\n- ");
        text.push_str(&event.line());
    }
    text
}
