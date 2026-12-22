//! Inputs to Next come from prepared rail data. Rendering and publishing
//! the phone snapshot both read these, including when the rail is folded.
use crate::{
    SheprdWindow,
    chat::{Route, chats::ChatPane},
    pull_request::{self, State},
};
use gpui::App;
use sheprd_remote_control::control::{
    pull_requests::MAX_PULL_REQUESTS,
    recommendations::{
        Checkout, PrFacts, RailFacts, Recommendations, failed_tests, rail_key, revision,
    },
};
use std::collections::BTreeMap;

impl SheprdWindow {
    fn next_checkout(&self, chat: &ChatPane, cx: &App) -> Option<Checkout> {
        let (index, id) = self.chat_workspace_id(chat)?;
        let view = self.endpoint_pr_view(index)?;
        let sessions = self.sessions(index);
        let workspace = sessions.each().find_map(|session| session.workspace(&id))?;
        let input = pull_request::session_workspace_input(workspace, &view.origin)?;
        let tree = workspace.worktree.as_ref();
        let dirty = tree.and_then(|tree| self.git.dirty(&tree.key, &input.branch));
        // A checkout the user or an agent protected is never offered for cleanup.
        let protected =
            tree.is_some_and(|tree| self.cleanup_protection(index, cx)(&tree.key, &input.branch));
        let ahead = tree.and_then(|tree| self.git.ahead(&tree.key, &input.branch));
        let cache = &self.menu.pr_cache;
        let unopened = ahead.is_some_and(|ahead| cache.unopened_input(&view, &input, &ahead.head));
        let pr = self
            .cached_workspace_pr(&view, workspace)
            .filter(|_| !unopened);
        let facts = match self.reported_pr_facts(index, &input) {
            Some(facts) => (!unopened).then_some(facts).flatten(),
            None => pr.as_ref().and_then(PrFacts::of),
        };
        Some(Checkout {
            pr: facts,
            cleanup: pr
                .as_ref()
                .filter(|pr| {
                    pr.state == State::Merged
                        && !protected
                        && tree.is_some_and(|tree| tree.linked)
                        && dirty == Some(false)
                })
                .map(|pr| revision((&pr.url, &pr.head_ref_oid))),
            unpublished: unopened
                || (pr.is_none() && dirty == Some(true) && cache.found_none(&view, &input)),
            dirty: dirty == Some(true),
        })
    }

    #[cfg(feature = "reviews")]
    fn next_issues(&self, chat: &ChatPane, pr: &PrFacts) -> Option<(u64, usize, u64)> {
        let (reviews, targets, _) = self.chat_reviews(chat)?;
        let target = targets.first()?;
        let mut ids: Vec<_> = reviews
            .findings
            .iter()
            .filter(|item| {
                item.finding.pr_number == Some(pr.number)
                    && item
                        .finding
                        .repository
                        .as_ref()
                        .is_none_or(|repo| repo.eq_ignore_ascii_case(&target.repository))
            })
            .map(|item| item.qualified_id())
            .collect();
        ids.sort_unstable();
        (!ids.is_empty()).then(|| (pr.revision, ids.len(), revision(ids)))
    }

    fn rail_facts(&self, _chat: &ChatPane, checkout: &Checkout) -> RailFacts {
        RailFacts {
            tests: None,
            clean_merged: checkout.cleanup,
            #[cfg(feature = "reviews")]
            issues: checkout
                .pr
                .as_ref()
                .and_then(|pr| self.next_issues(_chat, pr)),
            #[cfg(not(feature = "reviews"))]
            issues: None,
        }
    }

    pub(crate) fn chat_recommendations(&self, chat: &ChatPane, cx: &App) -> Recommendations {
        let checkout = self.next_checkout(chat, cx).unwrap_or_default();
        let mut rail = self.rail_facts(chat, &checkout);
        rail.tests = failed_tests(chat.session.transcript());
        checkout.suggest(&rail)
    }

    /// Asks again for the pull request of `chat`'s checkout, ahead of the
    /// routine poll: a turn may have pushed. Only the selected device's
    /// checkouts are asked here; the others report on their own.
    pub(crate) fn refresh_chat_pr(&mut self, pane_id: &str) {
        let Some((index, id)) = self
            .chats
            .pane(pane_id)
            .and_then(|chat| self.chat_workspace_id(chat))
        else {
            return;
        };
        if index != self.selected_endpoint || !self.main_signed_in() {
            return;
        }
        let Some(view) = self.endpoint_pr_view(index) else {
            return;
        };
        let sessions = self.sessions(index);
        let Some(input) = sessions
            .each()
            .find_map(|session| session.workspace(&id))
            .and_then(|workspace| pull_request::session_workspace_input(workspace, &view.origin))
        else {
            return;
        };
        self.sync_pr_scope();
        self.menu.pr_cache.refresh(input, std::time::Instant::now());
    }

    pub(crate) fn local_rail_facts(&self, cx: &App) -> BTreeMap<String, RailFacts> {
        self.chats
            .all_panes()
            .filter(|chat| matches!(chat.target.route, Route::Local))
            .filter_map(|chat| {
                let facts =
                    self.rail_facts(chat, &self.next_checkout(chat, cx).unwrap_or_default());
                (facts != RailFacts::default()).then(|| (rail_key(&chat.target.endpoint), facts))
            })
            .take(MAX_PULL_REQUESTS)
            .collect()
    }
}
