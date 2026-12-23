//! The chat's side of [`crate::watch`]: `sheprd chat watch`, watching the
//! pull requests the agent opens or pushes to, the rail panel that lists
//! them, and waking the agent with what changed.

use std::time::Instant;

use sheprd_chat_protocol::{
    CommandId, PullRequest, PullRequestAction, Rejection,
    watch::{PANEL_ID, panel},
};

use super::{Session, Update};

impl<R: FnMut(Update)> Session<R> {
    /// Watches the pull request at `url`, as `sheprd chat watch pr` asks.
    pub(super) fn watch_pull_request(&mut self, url: &str, each: bool) -> Result<(), Rejection> {
        let pull = PullRequest::parse(url.trim()).ok_or(Rejection::InvalidPullRequest)?;
        // A watch nobody can see listed is not started.
        if !self.watch_panel_fits() {
            return Err(Rejection::TooManyRailPanels);
        }
        let now = Instant::now();
        self.watches.watch(&pull, each, now)?;
        self.poll_watches(now);
        Ok(())
    }

    /// Stops watching the pull request at `url`, or every one.
    pub(super) fn unwatch_pull_request(&mut self, url: Option<&str>) -> Result<(), Rejection> {
        let url = match url.map(str::trim).filter(|url| !url.is_empty()) {
            Some(url) => Some(
                PullRequest::parse(url)
                    .ok_or(Rejection::InvalidPullRequest)?
                    .url,
            ),
            None => None,
        };
        self.watches.stop(url.as_deref());
        self.show_watches();
        Ok(())
    }

    /// Watches `pull` when the agent opened it or pushed to it.
    pub(super) fn arm_watch(&mut self, pull: &PullRequest) {
        let touched = pull.actions.iter().any(|action| {
            matches!(
                action,
                PullRequestAction::Created | PullRequestAction::Pushed
            )
        });
        if touched && self.watch_panel_fits() {
            self.watches.arm(pull, Instant::now());
        }
    }

    /// Takes what GitHub answered, starts the looks that are due, and wakes
    /// the agent with the update due by `now`.
    pub(super) fn poll_watches(&mut self, now: Instant) {
        let update = self.watches.poll(now, &self.config.cwd);
        self.show_watches();
        let Some(update) = update else {
            return;
        };
        match self.wake_with(
            CommandId::random(),
            crate::watch::HEADER,
            &update.text,
            None,
        ) {
            Ok(()) => {}
            Err(Rejection::QueueFull) => self.watches.hold(update, now),
            // A chat that ended or was settled has nobody to wake.
            Err(_) => {}
        }
    }

    /// Whether the rail lists the watches or has room to.
    fn watch_panel_fits(&self) -> bool {
        let panels = &self.transcript.rail_panels;
        panels.len() < sheprd_chat_protocol::MAX_RAIL_PANELS
            || panels.iter().any(|known| known.id == PANEL_ID)
    }

    /// Lists the watches in the rail, or removes the panel once none is
    /// left. Watches the rail has no more room to list, as when its panel
    /// was removed and others took its place, stop, with a notice.
    fn show_watches(&mut self) {
        let listed = self.watches.listed();
        let old = self
            .transcript
            .rail_panels
            .iter()
            .find(|known| known.id == PANEL_ID);
        let new = panel(&listed);
        if old == new.as_ref() {
            return;
        }
        let shown = match new {
            Some(new) => self.upsert_rail_panel(new),
            None => self.remove_rail_panel(PANEL_ID),
        };
        if shown.is_err() && self.watches.clear() {
            self.notice(
                sheprd_chat_protocol::NoticeLevel::Warning,
                "Sheprd stopped watching this chat's pull requests: the side rail has no room \
                 to list them. Remove a panel, then run `sheprd chat watch pr URL`."
                    .to_owned(),
            );
        }
    }
}
