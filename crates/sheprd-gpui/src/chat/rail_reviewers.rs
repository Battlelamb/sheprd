//! Who reviews the pull request a chat rail leads with, its branch's own,
//! and asking one of them for another review. Read in the background from a
//! window tick, for on-screen chats only: each pull request at most every
//! [`EVERY`], [`MAX_IN_FLIGHT`] at once, and [`MAX_KEPT`] kept. A read that
//! fails leaves the rail with GitHub's overall decision alone.

use crate::{
    SheprdWindow,
    avatars::ProfileAvatars,
    github::ServerToken,
    i18n::{Localize, fl},
    pr_actions::{
        self, Action, Target,
        reviewers::{self, Reviewer, Verdict},
    },
    window::Flash,
};
use gpui::{Context, Image};
use std::{
    collections::{HashMap, HashSet},
    sync::Arc,
    time::{Duration, Instant},
};

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests;

/// How often a shown pull request's reviewers are read again.
const EVERY: Duration = Duration::from_secs(60);
/// How long one that could not be read waits before it is tried again.
const RETRY: Duration = Duration::from_secs(300);
/// Reads at once, across every chat.
const MAX_IN_FLIGHT: usize = 2;
/// Pull requests kept; the oldest read goes first.
const MAX_KEPT: usize = 16;

#[derive(Default)]
pub(crate) struct RailReviewers {
    read: HashMap<String, Read>,
    in_flight: HashSet<String>,
    /// Reads that began before GitHub accepted a request for review, whose
    /// answers may still say the reviewer was not asked.
    outdated: HashSet<String>,
    avatars: ProfileAvatars,
    actions: pr_actions::Actions,
    /// The pull request and login a request for review is running for.
    asking: Option<(String, String)>,
}

struct Read {
    reviewers: Vec<Reviewer>,
    failed: bool,
    at: Instant,
}

/// The address a pull request's reviewers are kept under.
fn key(url: &str) -> String {
    url.to_ascii_lowercase()
}

impl RailReviewers {
    /// The reviewers of the pull request at `url` as last read.
    pub(crate) fn get(&self, url: &str) -> &[Reviewer] {
        self.read
            .get(&key(url))
            .map_or(&[], |read| read.reviewers.as_slice())
    }

    pub(crate) fn avatar(&self, reviewer: &Reviewer) -> Option<Arc<Image>> {
        self.avatars.get(reviewer.avatar.as_deref()?)
    }

    /// Whether `login` is being asked to review `url` now.
    pub(crate) fn asking(&self, url: &str, login: &str) -> bool {
        self.asking
            .as_ref()
            .is_some_and(|(asked, who)| asked.eq_ignore_ascii_case(url) && who == login)
    }

    fn due(&self, url: &str, now: Instant) -> bool {
        let key = key(url);
        if self.in_flight.contains(&key) || self.in_flight.len() >= MAX_IN_FLIGHT {
            return false;
        }
        self.read.get(&key).is_none_or(|read| {
            let wait = if read.failed { RETRY } else { EVERY };
            now.saturating_duration_since(read.at) >= wait
        })
    }

    /// Keeps what a read of `url` found; a failed one keeps what an earlier
    /// read found, so names do not blink out.
    pub(crate) fn finish(&mut self, url: &str, found: Option<Vec<Reviewer>>, now: Instant) {
        let key = key(url);
        self.in_flight.remove(&key);
        if self.outdated.remove(&key) {
            return;
        }
        if !self.read.contains_key(&key)
            && self.read.len() >= MAX_KEPT
            && let Some(oldest) = self
                .read
                .iter()
                .min_by_key(|(_, read)| read.at)
                .map(|(key, _)| key.clone())
        {
            self.read.remove(&oldest);
        }
        let read = self.read.entry(key).or_insert(Read {
            reviewers: Vec::new(),
            failed: false,
            at: now,
        });
        read.at = now;
        read.failed = found.is_none();
        if let Some(found) = found {
            read.reviewers = found;
        }
    }

    /// A person who asked for changes, an app that commented, one who
    /// approved, and one still asked.
    #[cfg(any(test, all(feature = "mockup", feature = "integration-test")))]
    pub(crate) fn seed_fixture(&mut self, url: &str) {
        let reviewer = |name: &str, bot: bool, verdict, unresolved| Reviewer {
            id: (!bot).then(|| "U_fixture".to_owned()),
            login: name.to_lowercase().replace(' ', "-"),
            name: name.to_owned(),
            avatar: None,
            bot,
            unresolved,
            verdict,
        };
        let found = vec![
            reviewer("Jonas Weber", false, Verdict::Waiting, 0), // i18n: data
            reviewer("Maya Chen", false, Verdict::ChangesRequested, 0), // i18n: data
            reviewer("greptile-apps", true, Verdict::Commented, 2), // i18n: data
            reviewer("Ines Novak", false, Verdict::Approved, 0), // i18n: data
        ];
        self.finish(url, Some(found), Instant::now());
    }

    fn poll_avatars(&mut self) -> bool {
        let urls = self
            .read
            .values()
            .flat_map(|read| &read.reviewers)
            .filter_map(|reviewer| reviewer.avatar.as_deref());
        self.avatars.poll(urls)
    }

    fn ask(
        &mut self,
        target: Target,
        url: &str,
        login: &str,
        token: ServerToken,
    ) -> sheprd_github::Result<()> {
        if self.actions.running().is_some() {
            return Err(pr_actions::Error::Busy.into());
        }
        let id = self
            .get(url)
            .iter()
            .find(|reviewer| reviewer.login == login)
            .and_then(|reviewer| reviewer.id.clone())
            .ok_or(pr_actions::Error::Target)?;
        self.actions.track(Some(target));
        self.actions.start(Action::RequestReview(id), &[], token)?;
        self.asking = Some((url.to_owned(), login.to_owned()));
        Ok(())
    }

    /// Notes that GitHub asked `login` to review `url`; the name to say it by.
    fn asked(&mut self, url: &str, login: String) -> String {
        let key = key(url);
        if self.in_flight.contains(&key) {
            self.outdated.insert(key.clone());
        }
        let reviewer = self.read.get_mut(&key).and_then(|read| {
            read.reviewers
                .iter_mut()
                .find(|reviewer| reviewer.login == login)
        });
        match reviewer {
            Some(reviewer) => {
                reviewer.verdict = Verdict::Waiting;
                reviewer.name.clone()
            }
            None => login,
        }
    }

    /// Takes the finished request. Once GitHub accepted it, the reviewer
    /// waits at once, before the next read says so.
    fn settle(&mut self) -> Option<Result<String, String>> {
        self.actions.poll();
        if !self.actions.take_settled() {
            return None;
        }
        let (url, login) = self.asking.take()?;
        if let Some(error) = self.actions.error() {
            return Some(Err(error.localize()));
        }
        Some(Ok(self.asked(&url, login)))
    }
}

impl SheprdWindow {
    /// Starts reading who reviews `pane_id`'s own pull request, when due.
    pub(crate) fn poll_chat_reviewers(&mut self, pane_id: &str, cx: &mut Context<Self>) {
        let Some(url) = self
            .chats
            .pane(pane_id)
            .filter(|chat| chat.rail)
            .and_then(|chat| self.chat_own_pull_request(chat))
            .map(|pull| pull.url)
        else {
            return;
        };
        if !self.rail_reviewers.due(&url, Instant::now()) {
            return;
        }
        // Only an open one still waits for anyone.
        let Some(target) = self
            .rail_pull_request(&url)
            .and_then(|pr| Target::try_from(&*pr).ok())
        else {
            return;
        };
        let Some(token) = self.rail_token(&target.owner) else {
            return;
        };
        self.rail_reviewers.in_flight.insert(key(&url));
        cx.spawn(async move |this, cx| {
            let found = cx
                .background_executor()
                .spawn(async move { reviewers::read(&target, &token) })
                .await
                .map_err(|error| tracing::debug!(%error, "Cannot read a pull request's reviewers"))
                .ok();
            let _ = this.update(cx, |this, cx| {
                this.rail_reviewers.finish(&url, found, Instant::now());
                cx.notify();
            });
        })
        .detach();
    }

    /// Asks `login` for another review of the pull request at `url`.
    pub(crate) fn ask_rail_review(&mut self, url: &str, login: &str, cx: &mut Context<Self>) {
        let target = self
            .rail_pull_request(url)
            .ok_or(pr_actions::Error::Target.into())
            .and_then(|pr| Target::try_from(&*pr));
        let result = target.and_then(|target| {
            let token = self
                .rail_token(&target.owner)
                .ok_or(sheprd_github::Error::Authentication)?;
            self.rail_reviewers.ask(target, url, login, token)
        });
        if let Err(error) = result {
            self.show_flash(
                Flash::warning(fl!("chat-rail-review-ask-failed", error = error.localize())),
                cx,
            );
        }
        cx.notify();
    }

    /// Takes loaded pictures and the finished request for review. Called
    /// from the window's poll task; returns whether anything changed.
    pub(crate) fn update_rail_reviewers(&mut self, cx: &mut Context<Self>) -> bool {
        let changed = self.rail_reviewers.poll_avatars();
        let flash = match self.rail_reviewers.settle() {
            None => return changed,
            Some(Ok(name)) => Flash::success(fl!("chat-rail-review-asked", name = name)),
            Some(Err(error)) => Flash::warning(fl!("chat-rail-review-ask-failed", error = error)),
        };
        self.show_flash(flash, cx);
        true
    }
}
