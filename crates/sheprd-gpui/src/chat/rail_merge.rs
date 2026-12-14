//! The merges agent rail buttons ask for (`RailAction::MergePullRequest`):
//! the confirmation a first click arms, and the merge a second click runs
//! through its own [`pr_actions::Actions`] worker, apart from the Git menu's,
//! which follows the focused branch. Every merge is the user's click on a
//! pull request the app sees open, green, and free of conflicts.

use crate::{
    SheprdWindow,
    github::{Server, ServerToken},
    i18n::{Localize, fl},
    pr_actions::{self, Action, Landing, Target},
    pull_request::{MergeState, Outcome, PullRequest, State},
    window::Flash,
};
use gpui::{Context, Window};
use std::time::{Duration, Instant};

mod auto;
#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests;

pub(crate) use auto::Auto;

/// How long an armed confirmation waits for its second click.
pub(crate) const CONFIRM_FOR: Duration = Duration::from_secs(5);

/// The Pull requests section's Merge now button's id, which arms its
/// confirmation apart from any agent button merging the same pull request.
pub(crate) const MERGE_NOW: &str = "chat-rail-merge-now";
/// A separate confirmation to use this computer's GitHub CLI just once.
pub(crate) const MERGE_CLI: &str = "chat-rail-merge-cli";
/// Its Merge when ready button's id.
pub(crate) const AUTO_MERGE: &str = "chat-rail-auto-merge";

#[derive(Default)]
pub(crate) struct RailMerge {
    actions: pr_actions::Actions,
    /// Stand in for the local gh subprocess and /user lookup in window tests.
    #[cfg(test)]
    cli_profile: Option<crate::github::Profile>,
    confirm: Option<Confirm>,
    /// The pull request the running or last merge is for.
    url: Option<String>,
    /// The pull request being read afresh before its confirmed merge.
    checking: Option<String>,
    /// The send button whose prompt shows for the user to confirm: its chat
    /// and its place in its panel.
    send: Option<(String, String)>,
    /// The pull requests merge when ready follows.
    auto: Vec<Auto>,
}

/// A merge button's first click, waiting for its second. It holds what the
/// user saw armed: a panel re-sent with another address in the same place,
/// or a branch that moved, needs a new first click.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Confirm {
    pane: String,
    button: String,
    url: String,
    head: String,
    until: Instant,
}

/// Which button merges what: the chat, the button's place in its panel,
/// the pull request's address, and the head commit its checks are for.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Armed<'a> {
    pub(crate) pane: &'a str,
    pub(crate) button: &'a str,
    pub(crate) url: &'a str,
}

impl Confirm {
    fn holds(&self, armed: Armed<'_>, head: &str, now: Instant) -> bool {
        self.pane == armed.pane
            && self.button == armed.button
            && self.url == armed.url
            && self.head == head
            && now < self.until
    }
}

/// How a merge button shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum MergeButton {
    /// Clickable to arm the confirmation.
    Ready,
    /// Armed: the next click merges.
    Confirm,
    /// A merge of it is running.
    Merging,
    /// Not open, not green, conflicting, or unknown.
    Blocked,
}

/// Whether `pr` can be merged now: open, not a draft, every check passed (or
/// none reported), and GitHub says it merges cleanly.
pub(crate) fn ready(pr: &PullRequest) -> bool {
    pr.state == State::Open
        && !pr.is_draft
        && pr.merge_state_status == MergeState::Clean
        && matches!(pr.checks_outcome(), None | Some(Outcome::Passed))
}

/// What merging `pr` sends: its merge queue when its base has one, else the
/// first method the repository allows, in GitHub's own order.
fn merge_action(pr: &PullRequest) -> Option<Action> {
    if pr.merge_queue {
        return Some(Action::Land(Landing::Queue));
    }
    pr.merge_methods.first().copied().map(Action::Merge)
}

impl RailMerge {
    /// How the `armed` button, whose pull request is `pr` (`None` when the
    /// app has not looked it up), shows at `now`.
    pub(crate) fn button(
        &self,
        armed: Armed<'_>,
        pr: Option<&PullRequest>,
        now: Instant,
    ) -> MergeButton {
        let merging = self.actions.running().is_some() && self.url.as_deref() == Some(armed.url);
        if merging || self.checking.as_deref() == Some(armed.url) {
            return MergeButton::Merging;
        }
        let Some(pr) = pr.filter(|pr| ready(pr)) else {
            return MergeButton::Blocked;
        };
        match &self.confirm {
            Some(confirm) if confirm.holds(armed, &pr.head_ref_oid, now) => MergeButton::Confirm,
            _ => MergeButton::Ready,
        }
    }

    /// A refused App merge offers another sign-in only for the exact PR
    /// and head GitHub refused. A different action clears the error.
    pub(crate) fn offers_cli(&self, pr: &PullRequest) -> bool {
        matches!(
            self.actions.error(),
            Some(sheprd_github::Error::PrActions(
                pr_actions::Error::AppMergeDenied
            ))
        ) && self
            .actions
            .target()
            .is_some_and(|target| target.url == pr.url && target.head() == pr.head_ref_oid)
            && !pr.merge_queue
            && pr.stack().is_none()
            && ready(pr)
    }

    /// The send button of chat `pane` whose prompt waits for confirmation.
    pub(crate) fn send_armed(&self, pane: &str) -> Option<&str> {
        self.send
            .as_ref()
            .filter(|(armed, _)| armed == pane)
            .map(|(_, button)| button.as_str())
    }

    /// Shows send button `button`'s prompt for confirmation, or hides it
    /// when it already shows.
    pub(crate) fn toggle_send(&mut self, pane: &str, button: &str) {
        if self.send_armed(pane) == Some(button) {
            self.send = None;
        } else {
            self.send = Some((pane.to_owned(), button.to_owned()));
        }
    }

    /// Hides the prompt waiting for confirmation.
    pub(crate) fn clear_send(&mut self) {
        self.send = None;
    }

    /// Starts merging the pull request at `url`, unless a merge already
    /// runs: then nothing changes, so the running one keeps its label.
    fn begin(
        &mut self,
        target: Target,
        url: &str,
        action: Action,
        allowed: &[crate::pull_request::MergeMethod],
        token: ServerToken,
    ) -> crate::Result<()> {
        if self.actions.running().is_some() {
            return Err(pr_actions::Error::Busy.into());
        }
        self.actions.track(Some(target));
        self.url = Some(url.to_owned());
        Ok(self.actions.start(action, allowed, token)?)
    }

    /// Arms the `armed` button for `head` until [`CONFIRM_FOR`] from `now`.
    fn arm(&mut self, armed: Armed<'_>, head: &str, now: Instant) {
        self.confirm = Some(Confirm {
            pane: armed.pane.to_owned(),
            button: armed.button.to_owned(),
            url: armed.url.to_owned(),
            head: head.to_owned(),
            until: now + CONFIRM_FOR,
        });
    }

    /// Whether the `armed` button was armed for `head` and still is at
    /// `now`; it is disarmed either way.
    fn take_confirmed(&mut self, armed: Armed<'_>, head: &str, now: Instant) -> bool {
        self.confirm
            .take()
            .is_some_and(|confirm| confirm.holds(armed, head, now))
    }
}

impl SheprdWindow {
    /// A click on agent rail button `button` of chat `pane` that merges the
    /// pull request at `url`: the first arms it for the head the app sees,
    /// the second, within [`CONFIRM_FOR`] and at that same head, merges it.
    pub(crate) fn click_rail_merge(
        &mut self,
        pane: &str,
        button: &str,
        url: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let now = Instant::now();
        let armed = Armed { pane, button, url };
        let (shown, head) = {
            let pr = self.rail_pull_request(url);
            if button == MERGE_CLI
                && !pr
                    .as_deref()
                    .is_some_and(|pr| self.rail_merge.offers_cli(pr))
            {
                return;
            }
            (
                self.rail_merge.button(armed, pr.as_deref(), now),
                pr.map(|pr| pr.head_ref_oid.clone()).unwrap_or_default(),
            )
        };
        match shown {
            MergeButton::Merging => {}
            MergeButton::Blocked => {
                self.show_flash(Flash::warning(fl!("chat-rail-merge-not-ready")), cx);
            }
            MergeButton::Ready => {
                self.rail_merge.arm(armed, &head, now);
                // Redraw once the confirmation lapses, so it does not linger.
                cx.spawn_in(window, async move |this, cx| {
                    cx.background_executor().timer(CONFIRM_FOR).await;
                    let _ = this.update(cx, |_, cx| cx.notify());
                })
                .detach();
            }
            MergeButton::Confirm => {
                if self.rail_merge.take_confirmed(armed, &head, now) {
                    self.start_rail_merge(url, &head, button == MERGE_CLI, cx);
                }
            }
        }
        cx.notify();
    }

    /// Reads the pull request at `url` afresh, then merges it if it is still
    /// ready at the confirmed `head`: what the app showed may be minutes old,
    /// and a check that failed since, on the same commit, would not stop
    /// GitHub, which only refuses a moved head.
    fn start_rail_merge(&mut self, url: &str, head: &str, use_cli: bool, cx: &mut Context<Self>) {
        if self.rail_merge.checking.is_some() || self.rail_merge.actions.running().is_some() {
            self.show_flash(Flash::warning(pr_actions::Error::Busy.localize()), cx);
            return;
        }
        let account = crate::chat::rail_pulls::parts(url).and_then(|(owner, ..)| {
            let tokens = self.pr_tokens()?;
            let (token, login) = tokens.reader(&Server::GitHub, &owner)?;
            Some((token.clone(), login.to_owned()))
        });
        self.rail_merge.checking = Some(url.to_owned());
        self.show_flash(
            Flash::hint(fl!("chat-rail-merge-checking", url = safe(url))),
            cx,
        );
        #[cfg(test)]
        let cli_profile = self.rail_merge.cli_profile.take();
        let (url, head) = (url.to_owned(), head.to_owned());
        cx.spawn(async move |this, cx| {
            let asked = url.clone();
            let read = cx
                .background_executor()
                .spawn(async move {
                    let (mut token, login) = account.ok_or(sheprd_github::Error::Authentication)?;
                    if use_cli {
                        #[cfg(not(test))]
                        let profile = sheprd_github::cli::profile()?;
                        #[cfg(test)]
                        let profile = cli_profile
                            .ok_or(sheprd_github::cli::Error::SignedOut)
                            .map_err(sheprd_github::Error::from)?;
                        token = sheprd_github::cli::token_for_login(&profile, &login)?;
                    }
                    let pr = crate::chat::rail_pulls::read(&asked, &token)?
                        .ok_or(pr_actions::Error::MergeChanged)?;
                    Ok((pr, token, login))
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.rail_merge.checking = None;
                this.merge_checked(&url, &head, use_cli, read, cx);
                cx.notify();
            });
        })
        .detach();
    }

    /// Merges the pull request `read` found at `url`, if it is ready at the
    /// confirmed `head`.
    fn merge_checked(
        &mut self,
        url: &str,
        head: &str,
        use_cli: bool,
        read: crate::Result<(PullRequest, ServerToken, String)>,
        cx: &mut Context<Self>,
    ) {
        let result = (|| -> crate::Result<()> {
            let (pr, token, login) = read?;
            if use_cli && !self.rail_merge.offers_cli(&pr) {
                return Err(pr_actions::Error::MergeChanged.into());
            }
            self.rail_pulls
                .finish(url, Some(pr.clone()), Instant::now());
            if !(ready(&pr) && !head.is_empty() && pr.head_ref_oid == head) {
                return Err(pr_actions::Error::MergeChanged.into());
            }
            let action = merge_action(&pr).ok_or(pr_actions::Error::MergeMethod)?;
            let target = Target::try_from(&pr)?;
            // A device or account change while checking must not redirect a write.
            let tokens = self
                .pr_tokens()
                .ok_or(sheprd_github::Error::Authentication)?;
            if tokens.login_for(&target.server, &target.owner) != Some(login.as_str()) {
                return Err(sheprd_github::Error::Authentication.into());
            }
            self.rail_merge
                .begin(target, &pr.url, action, &pr.merge_methods, token)
        })();
        match result {
            Ok(()) => self.show_flash(
                Flash::hint(fl!("chat-rail-merge-started", url = safe(url))),
                cx,
            ),
            Err(error) => {
                // Nothing reached GitHub: merge when ready may try again.
                if !use_cli {
                    self.rail_merge.auto_unsent(url, Instant::now());
                }
                self.show_flash(
                    Flash::warning(fl!("chat-rail-merge-failed", error = error.localize())),
                    cx,
                );
            }
        }
    }

    /// Drains the rail's merge worker; says how a finished merge went.
    /// Called from the window's poll task.
    pub(crate) fn update_rail_merge(&mut self, cx: &mut Context<Self>) -> bool {
        let changed = self.rail_merge.actions.poll() | self.drive_auto_merge(cx);
        if self.rail_merge.actions.take_settled() {
            if let Some(url) = self.rail_merge.url.clone() {
                let merged = self.rail_merge.actions.outcome().is_some();
                let error = self.rail_merge.actions.error().map(Localize::localize);
                self.rail_merge.auto_settled(&url, merged, error.as_deref());
            }
            let flash = match (
                self.rail_merge.actions.outcome(),
                self.rail_merge.actions.error(),
            ) {
                (Some(outcome), _) => Flash::success(outcome.message.clone()),
                (None, Some(error)) => {
                    Flash::warning(fl!("chat-rail-merge-failed", error = error.localize()))
                }
                (None, None) => return true,
            };
            self.show_flash(flash, cx);
            return true;
        }
        changed
    }
}

/// A pull request's address as a message quotes it.
fn safe(url: &str) -> String {
    crate::notifications::safe_text(url, 200)
}
