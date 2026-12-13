//! The live side of agent rail buttons: whether a button's conditions
//! ([`RailWhen`]) hold now, from the app's own pull request lookups and
//! Greptile review, and what a merge button says while it waits for its
//! confirmation or runs.

use crate::{
    SheprdWindow,
    chat::{
        chats::ChatPane,
        rail_merge::{self, Armed, MergeButton},
    },
    i18n::fl,
    pull_request::{MergeState, Outcome, PullRequest},
};
use crate::{config::corners, fonts::StyledFont, notifications::safe_text};
use gpui::{prelude::*, *};
use sheprd_chat_protocol::{RailAction, RailButton, RailWhen, rail::MAX_ACTION_PROMPT_BYTES};
use std::time::Instant;

/// Whether `when`, a condition on pull request `pr`, holds. Greptile
/// conditions are answered by [`SheprdWindow::rail_when_holds`].
pub(super) fn pr_condition(when: &RailWhen, pr: &PullRequest) -> bool {
    match when {
        RailWhen::PrReady { .. } => rail_merge::ready(pr),
        RailWhen::PrConflicts { .. } => pr.merge_state_status == MergeState::Dirty,
        RailWhen::ChecksFailed { .. } => pr.checks_outcome() == Some(Outcome::Failed),
        RailWhen::GreptileBelow { .. } => false,
    }
}

impl SheprdWindow {
    /// Whether `when` holds now. Unknown is no: a pull request the app has
    /// not looked up, or a review Greptile has not scored, shows nothing.
    pub(super) fn rail_when_holds(&self, chat: &ChatPane, when: &RailWhen) -> bool {
        if let RailWhen::GreptileBelow { url, score } = when {
            return self
                .greptile_score(chat, url)
                .is_some_and(|best| best < *score);
        }
        self.rail_pull_request(when.url())
            .is_some_and(|pr| pr_condition(when, &pr))
    }

    /// The confidence in the pull request at `url`, out of 5, from the
    /// chat's reviews: the lowest any enabled review service gave, so a
    /// button waiting for a better score shows while one still scores low.
    #[cfg(feature = "reviews")]
    fn greptile_score(&self, chat: &ChatPane, url: &str) -> Option<u8> {
        let (owner, repo, number) = crate::chat::rail_pulls::parts(url)?;
        let (reviews, _, _) = self.chat_reviews(chat)?;
        let repo = format!("{owner}/{repo}");
        reviews
            .services
            .iter()
            .filter_map(|service| service.insights)
            .filter_map(|insights| review_score(&insights.reviews, &repo, number))
            .min()
    }

    #[cfg(not(feature = "reviews"))]
    fn greptile_score(&self, _: &ChatPane, _: &str) -> Option<u8> {
        None
    }

    /// Whether `button` shows: always without conditions, else while any of
    /// them holds.
    pub(super) fn rail_button_shown(&self, chat: &ChatPane, button: &RailButton) -> bool {
        button.when.is_empty()
            || button
                .when
                .iter()
                .any(|when| self.rail_when_holds(chat, when))
    }

    /// How merge button `id` of chat `pane`, which merges `url`, shows now,
    /// and its label.
    pub(super) fn rail_merge_button(
        &self,
        pane: &str,
        id: &str,
        url: &str,
        label: &str,
    ) -> (MergeButton, String) {
        let pr = self.rail_pull_request(url);
        let armed = Armed {
            pane,
            button: id,
            url,
        };
        let shown = self.rail_merge.button(armed, pr.as_deref(), Instant::now());
        let label = match shown {
            MergeButton::Confirm if id == rail_merge::MERGE_CLI => fl!(
                "chat-rail-merge-cli-confirm",
                number = pr.as_ref().map_or(0, |pr| pr.number)
            ),
            MergeButton::Confirm => fl!(
                "chat-rail-merge-confirm",
                number = pr.as_ref().map_or(0, |pr| pr.number)
            ),
            MergeButton::Merging => fl!("chat-rail-merge-running"),
            MergeButton::Ready | MergeButton::Blocked => label.to_owned(),
        };
        (shown, label)
    }
}

impl SheprdWindow {
    /// The prompt of send button `button` of chat `pane`, shown in full for
    /// the user to send or cancel: a button's label is the agent's, so the
    /// text it would send as the user's turn shows before it goes.
    pub(super) fn render_rail_send_confirm(
        &self,
        pane: &str,
        button: &str,
        prompt: &str,
        cx: &mut Context<Self>,
    ) -> Div {
        let theme = &self.theme;
        let small = self.chat_small_text();
        let action = |name: &str, label: String, primary: bool| {
            let fill = if primary {
                theme.primary()
            } else {
                theme.active
            };
            let selector = format!("{name}-{button}");
            div()
                .id(SharedString::from(selector.clone()))
                .debug_selector(move || selector.clone())
                .px(px(8.))
                .py(px(2.))
                .rounded(px(corners::CONTROL))
                .bg(rgb(fill))
                .text_color(rgb(theme.text_on(fill)))
                .text_size(small * 0.92)
                .font_weight(FontWeight::SEMIBOLD)
                .cursor_pointer()
                .child(label)
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        };
        let (send_pane, text) = (pane.to_owned(), prompt.to_owned());
        let send = action("rail-send-go", fl!("chat-rail-send-go"), true).on_click(cx.listener(
            move |this, _: &ClickEvent, _, cx| {
                cx.stop_propagation();
                this.rail_merge.clear_send();
                let _ = this.send_rail_prompt(&send_pane, &text, cx);
            },
        ));
        let cancel = action("rail-send-cancel", fl!("chat-rail-send-cancel"), false).on_click(
            cx.listener(|this, _: &ClickEvent, _, cx| {
                cx.stop_propagation();
                this.rail_merge.clear_send();
                cx.notify();
            }),
        );
        let selector = format!("rail-send-confirm-{button}");
        div()
            .debug_selector(move || selector.clone())
            .flex()
            .flex_col()
            .gap(px(6.))
            .p(px(8.))
            .rounded(px(corners::SMALL))
            .border_1()
            .border_color(rgb(theme.active))
            .bg(rgb(theme.surface))
            .text_size(small * 0.92)
            .child(
                div()
                    .text_color(rgb(theme.muted))
                    .child(fl!("chat-rail-send-confirm")),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .text_font(&self.config.terminal)
                    .text_color(rgb(theme.foreground))
                    .children(prompt.lines().map(|line| {
                        div()
                            .min_h(px(4.))
                            .child(safe_text(line, MAX_ACTION_PROMPT_BYTES))
                    })),
            )
            .child(div().flex().gap(px(6.)).child(send).child(cancel))
    }
}

/// The pull request a merge button merges.
pub(super) fn merge_url(button: &RailButton) -> Option<&str> {
    match &button.action {
        RailAction::MergePullRequest { url } => Some(url),
        _ => None,
    }
}

/// The lowest confidence Greptile gave pull request `number` of `repo`
/// (`OWNER/REPO`) among `reviews`.
#[cfg(feature = "reviews")]
pub(super) fn review_score(
    reviews: &[sheprd_review::PullRequestReview],
    repo: &str,
    number: u64,
) -> Option<u8> {
    reviews
        .iter()
        .filter(|review| review.pr_number == number && review.repository.eq_ignore_ascii_case(repo))
        .filter_map(|review| review.confidence_score)
        .min()
}

#[cfg(all(test, feature = "reviews"))]
mod tests {
    use super::review_score;
    use sheprd_review::PullRequestReview;

    fn review(repository: &str, pr_number: u64, score: u8) -> PullRequestReview {
        PullRequestReview {
            repository: repository.into(),
            pr_number,
            title: None,
            status: None,
            confidence_score: Some(score),
            unaddressed_count: 0,
            addressed_count: 0,
            url: None,
        }
    }

    #[test]
    fn a_condition_reads_its_own_pull_requests_score() {
        let reviews = [
            review("o/r", 1, 5),
            review("o/r", 2, 2),
            review("o/other", 1, 1),
        ];
        assert_eq!(review_score(&reviews, "O/R", 1), Some(5));
        assert_eq!(review_score(&reviews, "o/r", 2), Some(2));
        assert_eq!(review_score(&reviews, "o/r", 3), None);
    }
}
