//! The branch's own pull request in the rail's Pull requests section: its
//! verdict in one line, the bar of its checks, then only what needs someone,
//! with what is fine folded into one line of ticks.

use super::{
    marks::{self, Mark, child_row, mark},
    verdict::{Checks, Verdict, base_trouble, changes_requested, detail},
};
use crate::{
    SheprdWindow,
    chat::chats::ChatPane,
    i18n::fl,
    notifications::safe_text,
    pr_actions::reviewers::{Reviewer, Verdict as Stand},
    pull_request::{MergeState, PullRequest, State},
};
use gpui::{prelude::*, *};

/// The draft that asks the agent to bring the base branch in. Its name comes
/// from the repository, so it is quoted as data.
pub(super) fn base_prompt(pr: &PullRequest) -> String {
    let base = safe_text(&pr.base_ref_name, 100);
    let (how, resolve) = if pr.merge_state_status == MergeState::Dirty {
        ("conflicts with", "resolve the conflicts, ") // i18n: data
    } else {
        ("is behind", "") // i18n: data
    };
    format!(
        "Pull request #{number} {how} {base:?}. Bring {base:?} into the branch, {resolve}run the relevant checks, and push.", // i18n: data
        number = pr.number,
    )
}

/// Up to two letters standing in for a picture.
fn initials(name: &str) -> String {
    name.split(|c: char| c.is_whitespace() || c == '-')
        .filter_map(|word| word.chars().find(|c| c.is_alphanumeric()))
        .take(2)
        .flat_map(char::to_uppercase)
        .collect()
}

impl SheprdWindow {
    /// How tall a line of the status is.
    pub(super) fn chat_rail_status_row(&self) -> Pixels {
        self.chat_small_text() * 2.
    }

    /// A line of the status: its `mark`, `label`, and room for more.
    pub(super) fn chat_rail_status_line(
        &self,
        shown: Mark,
        id: impl Into<ElementId>,
        label: String,
    ) -> Div {
        div()
            .h(self.chat_rail_status_row())
            .flex()
            .items_center()
            .gap(px(9.))
            .child(mark(shown, id, &self.theme))
            .child(div().flex_1().min_w_0().truncate().child(label))
    }

    /// A quiet word at the end of a line.
    pub(super) fn chat_rail_status_word(&self, word: String) -> Div {
        div()
            .flex_none()
            .text_size(self.chat_small_text() * 0.92)
            .text_color(rgb(self.theme.subtext()))
            .child(word)
    }

    pub(super) fn render_chat_rail_status(
        &self,
        chat: &ChatPane,
        pr: &PullRequest,
        row: usize,
        cx: &mut Context<Self>,
    ) -> Div {
        let theme = &self.theme;
        let small = self.chat_small_text();
        let open = pr.state == State::Open;
        let reviewers = if open {
            self.rail_reviewers.get(&pr.url)
        } else {
            &[]
        };
        let approvals = reviewers
            .iter()
            .filter(|reviewer| reviewer.verdict == Stand::Approved)
            .count();
        let verdict = Verdict::of(pr);
        let checks = Checks::of(pr);
        let headline = div()
            .flex()
            .flex_col()
            .child(
                div()
                    .debug_selector(|| "chat-rail-verdict".into())
                    .text_size(small * 1.4)
                    .line_height(relative(1.3))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(verdict.headline()),
            )
            .children(detail(pr, verdict, approvals).map(|detail| {
                div()
                    .text_size(small * 0.92)
                    .text_color(rgb(theme.subtext()))
                    .child(detail)
            }));
        let status = div().flex().flex_col().gap(px(10.)).text_size(small);
        // A merged or closed one's checks and reviews are history.
        if !open {
            return status.child(headline);
        }
        let list = div()
            .flex()
            .flex_col()
            .children(self.render_chat_rail_failed_checks(chat, pr, row, cx))
            .children(self.render_chat_rail_reviews_group(pr, reviewers, cx))
            .children(self.render_chat_rail_base(chat, pr, cx))
            .children(self.render_chat_rail_running_checks(chat, pr, row, cx))
            .children(self.render_chat_rail_awaited(reviewers));
        status
            .child(headline)
            .when(checks.total() > 0, |status| {
                status.child(
                    marks::checks_bar(
                        (checks.failed, checks.passed, checks.running),
                        ("chat-rail-checks-bar", row),
                        theme,
                    )
                    .debug_selector(|| "chat-rail-checks-bar".into()),
                )
            })
            .child(list)
            .children(self.render_chat_rail_ticks(pr, verdict, checks, reviewers))
            .children(self.render_chat_rail_merge_now(chat, pr, cx))
    }

    /// Reviews that ask for something: requested changes, and comments while
    /// conversations are unresolved.
    fn render_chat_rail_reviews_group(
        &self,
        pr: &PullRequest,
        reviewers: &[Reviewer],
        cx: &mut Context<Self>,
    ) -> Option<Div> {
        let unresolved = pr.review_threads_unresolved;
        let changes = changes_requested(pr);
        if !changes && unresolved == 0 {
            return None;
        }
        let shown: Vec<_> = reviewers
            .iter()
            .filter(|reviewer| match reviewer.verdict {
                Stand::ChangesRequested => true,
                Stand::Commented => unresolved > 0,
                Stand::Approved | Stand::Waiting => false,
            })
            .collect();
        let word = if changes {
            fl!("chat-rail-verdict-changes")
        } else {
            fl!("chat-rail-review-unresolved", count = unresolved)
        };
        let header = self
            .chat_rail_status_line(
                if changes { Mark::Bad } else { Mark::Comment },
                "chat-rail-reviews-mark",
                fl!("chat-rail-reviews"),
            )
            .child(self.chat_rail_status_word(word));
        let last = shown.len().saturating_sub(1);
        let rows: Vec<_> = shown
            .into_iter()
            .enumerate()
            .map(|(index, reviewer)| {
                let row = self.render_chat_rail_reviewer(pr, reviewer, index, cx);
                child_row(index == last, self.chat_rail_status_row(), row, &self.theme)
            })
            .collect();
        Some(
            div()
                .debug_selector(|| "chat-rail-reviews".into())
                .flex()
                .flex_col()
                .child(header)
                .children(rows),
        )
    }

    fn render_chat_rail_reviewer(
        &self,
        pr: &PullRequest,
        reviewer: &Reviewer,
        index: usize,
        cx: &mut Context<Self>,
    ) -> Div {
        let theme = &self.theme;
        let asking = self.rail_reviewers.asking(&pr.url, &reviewer.login);
        let again = reviewer.id.is_some() && reviewer.verdict == Stand::ChangesRequested;
        let ask = (again && !asking).then(|| {
            let (url, login) = (pr.url.clone(), reviewer.login.clone());
            let label = fl!("chat-rail-review-again", name = reviewer.name.clone());
            let tip: SharedString = label.clone().into();
            let (foreground, surface) = (theme.foreground, theme.surface);
            let hover = crate::config::mix(theme.active, theme.foreground, 12);
            div()
                .id(("chat-rail-review-again", index))
                .debug_selector(move || format!("chat-rail-review-again-{index}"))
                .role(Role::Button)
                .aria_label(label)
                .flex_none()
                .size(px(20.))
                .rounded_full()
                .bg(rgb(theme.active))
                .hover(move |button| button.bg(rgb(hover)))
                .cursor_pointer()
                .flex()
                .items_center()
                .justify_center()
                .child(marks::icon("icons/refresh.svg", 11., theme.subtext()))
                .tooltip(move |_, cx| {
                    cx.new(|_| crate::menu::SettingsHint {
                        text: tip.clone(),
                        foreground,
                        surface,
                    })
                    .into()
                })
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                    cx.stop_propagation();
                    this.ask_rail_review(&url, &login, cx);
                }))
        });
        let stands = if reviewer.verdict == Stand::ChangesRequested {
            Mark::Bad
        } else {
            Mark::Comment
        };
        div()
            .h(self.chat_rail_status_row())
            .flex()
            .items_center()
            .gap(px(8.))
            .child(self.render_chat_rail_face(reviewer))
            .child(div().min_w_0().truncate().child(reviewer.name.clone()))
            .children(ask)
            .when(asking, |row| {
                row.child(mark(Mark::Busy, "chat-rail-review-asking", theme))
            })
            .child(div().flex_1())
            .child(mark(stands, ("chat-rail-review-mark", index), theme))
    }

    /// A reviewer's picture, or their initials until it loads.
    fn render_chat_rail_face(&self, reviewer: &Reviewer) -> Div {
        let theme = &self.theme;
        let face = div().flex_none().size(px(17.)).rounded_full();
        match self.rail_reviewers.avatar(reviewer) {
            Some(image) => face.child(img(image).size_full().rounded_full()),
            None => face
                .bg(rgb(theme.active))
                .flex()
                .items_center()
                .justify_center()
                .text_size(px(7.5))
                .font_weight(FontWeight::BOLD)
                .text_color(rgb(theme.text_on(theme.active)))
                .child(initials(&reviewer.name)),
        }
    }

    /// The branch, when it conflicts with or is behind its base.
    fn render_chat_rail_base(
        &self,
        chat: &ChatPane,
        pr: &PullRequest,
        cx: &mut Context<Self>,
    ) -> Option<Div> {
        let trouble = base_trouble(pr)?;
        let pane = chat.target.pane_id.clone();
        let prompt = base_prompt(pr);
        Some(
            self.chat_rail_status_line(Mark::Bad, "chat-rail-base-mark", trouble)
                .child(
                    self.render_chat_rail_fix("chat-rail-base-fix", 0)
                        .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                            cx.stop_propagation();
                            this.draft_chat_prompt(&pane, &prompt, window, cx);
                        })),
                ),
        )
    }

    /// Those asked who have not answered: each app, then the people together.
    fn render_chat_rail_awaited(&self, reviewers: &[Reviewer]) -> Vec<Div> {
        let waiting = || {
            reviewers
                .iter()
                .filter(|reviewer| reviewer.verdict == Stand::Waiting)
        };
        let people: Vec<_> = waiting()
            .filter(|reviewer| !reviewer.bot)
            .map(|reviewer| reviewer.name.as_str())
            .collect();
        let mut rows: Vec<_> = waiting()
            .filter(|reviewer| reviewer.bot)
            .enumerate()
            .map(|(index, reviewer)| {
                self.chat_rail_status_line(
                    Mark::Busy,
                    ("chat-rail-reviewing", index),
                    reviewer.name.clone(),
                )
                .child(self.chat_rail_status_word(fl!("chat-rail-review-reviewing")))
            })
            .collect();
        if !people.is_empty() {
            rows.push(
                self.chat_rail_status_line(Mark::Waiting, "chat-rail-awaited", people.join(", "))
                    .debug_selector(|| "chat-rail-awaited".into())
                    .child(self.chat_rail_status_word(fl!("chat-rail-review-waiting"))),
            );
        }
        rows
    }

    /// What is fine, in one line of ticks.
    fn render_chat_rail_ticks(
        &self,
        pr: &PullRequest,
        verdict: Verdict,
        checks: Checks,
        reviewers: &[Reviewer],
    ) -> Option<Div> {
        let theme = &self.theme;
        let mut fine = Vec::new();
        // Every other verdict already counts them under the headline.
        if matches!(verdict, Verdict::Fix(_)) && checks.passed > 0 {
            fine.push(fl!("chat-rail-verdict-passed", count = checks.passed));
        }
        fine.extend(
            reviewers
                .iter()
                .filter(|reviewer| match reviewer.verdict {
                    Stand::Approved => true,
                    Stand::Commented => pr.review_threads_unresolved == 0,
                    Stand::ChangesRequested | Stand::Waiting => false,
                })
                .map(|reviewer| reviewer.name.clone()),
        );
        if matches!(
            pr.merge_state_status,
            MergeState::Clean | MergeState::Blocked | MergeState::Unstable | MergeState::HasHooks
        ) {
            fine.push(fl!("chat-rail-verdict-no-conflicts"));
        }
        let green = super::Hues::of(theme).green;
        (!fine.is_empty()).then(|| {
            div()
                .debug_selector(|| "chat-rail-ticks".into())
                .flex()
                .flex_wrap()
                .gap_x(px(12.))
                .gap_y(px(4.))
                .text_size(self.chat_small_text() * 0.92)
                .text_color(rgb(theme.subtext()))
                .children(fine.into_iter().map(|label| {
                    div()
                        .min_w_0()
                        .flex()
                        .items_center()
                        .gap(px(5.))
                        .child(marks::icon("icons/check.svg", 11., green))
                        .child(div().min_w_0().truncate().child(label))
                }))
        })
    }
}
