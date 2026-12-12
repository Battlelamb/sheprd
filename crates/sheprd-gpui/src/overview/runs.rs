//! Failed orchestrator runs, shown as a dismissible notice above the agent
//! list rather than as agent rows: a run is not an agent, has no pane to
//! open or reply to, and a stale one would otherwise ask for the user
//! forever. Only runs that failed in the last [`RECENT`] are shown, and
//! Dismiss hides one for the rest of the session. Open reveals the run's
//! item on its list (Pull requests, Issues, or Tasks) past the section's
//! filters, else shows the section that would list it.

use super::{presets, view::pill};
use crate::{
    SheprdWindow,
    config::mix,
    devices_overview::Look,
    i18n::fl,
    orchestrator::{ItemKey, Provider, RunState},
    sidebar::ActivityPanel,
};
use gpui::{prelude::*, *};
use sheprd_client::protocol::AgentStatus;
use std::{
    collections::HashSet,
    time::{Duration, SystemTime},
};

/// How long a failed run stays on the page.
pub(super) const RECENT: Duration = Duration::from_secs(24 * 60 * 60);
/// Runs listed before the rest fold into "+N more".
const SHOWN: usize = 3;
/// A run's message is untrusted; the notice has one line for it.
const MESSAGE_LIMIT: usize = 200;

/// One failed run, as the notice shows it.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct FailedRun {
    pub id: String,
    /// The canonical key of the run's item.
    pub item_key: String,
    /// The item's identifier and title, such as `#2029 Fix the sidebar`.
    pub title: String,
    pub message: String,
    pub host: String,
    pub at: SystemTime,
    /// The section that lists the run's item.
    pub panel: ActivityPanel,
}

/// The section listing an item: pull requests by their key or link, beads
/// as tasks, and everything else as issues.
pub(super) fn panel_of(native_id: &str, pull_request: bool, beads: bool) -> ActivityPanel {
    if pull_request || native_id.starts_with("pr/") {
        ActivityPanel::PullRequests
    } else if beads {
        ActivityPanel::Tasks
    } else {
        ActivityPanel::Issues
    }
}

/// The section listing the item `key`, a canonical item key, names; Issues
/// when the key does not parse.
pub(super) fn panel_of_key(key: &str) -> ActivityPanel {
    key.parse::<ItemKey>().map_or(ActivityPanel::Issues, |key| {
        panel_of(
            &key.native_id,
            false,
            key.source.provider == Provider::Beads,
        )
    })
}

/// Whether a run that failed `at` is still worth showing at `now` and was
/// not dismissed.
pub(super) fn shown(
    id: &str,
    at: SystemTime,
    now: SystemTime,
    dismissed: &HashSet<String>,
) -> bool {
    !dismissed.contains(id) && now.duration_since(at).map_or(true, |age| age < RECENT)
}

impl SheprdWindow {
    /// The open orchestrators' recent failed runs, newest first, each once.
    pub(super) fn overview_failed_runs(&self, now: SystemTime, cx: &App) -> Vec<FailedRun> {
        let mut seen = HashSet::new();
        let mut runs = Vec::new();
        for (_, view) in self.orchestrator_views() {
            for (target, items, listed) in view.read(cx).listed() {
                let host = self
                    .endpoints
                    .iter()
                    .find(|endpoint| endpoint.connection.target == *target)
                    .map(|endpoint| endpoint.label.clone())
                    .unwrap_or_default();
                for run in listed {
                    let at: SystemTime = run.updated_at.into();
                    if run.state != RunState::Failed
                        || !shown(&run.id, at, now, &self.overview.dismissed_runs)
                        || !seen.insert(run.id.clone())
                    {
                        continue;
                    }
                    let item = items
                        .iter()
                        .find(|item| item.key.canonical() == run.item_key);
                    let title = item.map_or_else(
                        || crate::orchestrator::key_label(&run.item_key),
                        |item| format!("{} {}", item.identifier, item.title),
                    );
                    let panel = match item {
                        Some(item) => panel_of(
                            &item.key.native_id,
                            item.pull_request.is_some(),
                            item.key.source.provider == Provider::Beads,
                        ),
                        // A run can outlive its listed item; its key still
                        // says what the item is.
                        None => panel_of_key(&run.item_key),
                    };
                    let panel = match panel {
                        ActivityPanel::Tasks
                            if !self.activity_panel_listed(ActivityPanel::Tasks) =>
                        {
                            ActivityPanel::Issues
                        }
                        panel => panel,
                    };
                    runs.push(FailedRun {
                        id: run.id.clone(),
                        item_key: run.item_key.clone(),
                        title,
                        message: run
                            .message
                            .as_deref()
                            .map(|message| crate::notifications::safe_text(message, MESSAGE_LIMIT))
                            .unwrap_or_else(|| run.agent.clone()),
                        host: host.clone(),
                        at,
                        panel,
                    });
                }
            }
        }
        runs.sort_by_key(|run| std::cmp::Reverse(run.at));
        runs
    }

    /// The notice above the list, while a recent run failed.
    pub(super) fn render_overview_runs(
        &self,
        look: &Look,
        now: SystemTime,
        cx: &mut Context<Self>,
    ) -> Option<Div> {
        let runs = self.overview_failed_runs(now, cx);
        if runs.is_empty() {
            return None;
        }
        let theme = look.theme;
        let color = look.status(AgentStatus::Blocked);
        let more = runs.len().saturating_sub(SHOWN);
        let mut notice = div()
            .debug_selector(|| "overview-runs".into())
            .flex_none()
            .mx_3()
            .mt_2()
            .px_2()
            .py_1()
            .flex()
            .flex_col()
            .gap_1()
            .rounded(px(crate::config::corners::CONTROL))
            .border_1()
            .border_color(rgb(mix(theme.background, color, 30)))
            .bg(rgb(mix(theme.background, color, 6)))
            .text_size(look.small());
        for run in runs.into_iter().take(SHOWN) {
            notice = notice.child(self.overview_run_line(look, run, now, cx));
        }
        if more > 0 {
            notice = notice.child(
                div()
                    .text_color(rgb(theme.muted))
                    .child(fl!("overview-runs-more", count = more)),
            );
        }
        Some(notice)
    }

    fn overview_run_line(
        &self,
        look: &Look,
        run: FailedRun,
        now: SystemTime,
        cx: &mut Context<Self>,
    ) -> Div {
        let theme = look.theme;
        let color = look.status(AgentStatus::Blocked);
        let FailedRun {
            id,
            item_key,
            title,
            message,
            host,
            at,
            panel,
        } = run;
        let open = pill(
            format!("overview-run-open-{id}"),
            "icons/arrow-right.svg",
            fl!("overview-open"),
            look,
        )
        .on_click(cx.listener(move |this, _, window, cx| {
            cx.stop_propagation();
            // The item's row, revealed past the section's filters, else the
            // section that would list it.
            if !this.reveal_orchestrator_item(&item_key, window, cx) {
                this.show_activity_panel(panel, window, cx);
            }
        }));
        let dismissed = id.clone();
        let dismiss = pill(
            format!("overview-run-dismiss-{id}"),
            "icons/close.svg",
            fl!("overview-run-dismiss"),
            look,
        )
        .on_click(cx.listener(move |this, _, _, cx| {
            cx.stop_propagation();
            this.overview.dismissed_runs.insert(dismissed.clone());
            cx.notify();
        }));
        let selector = format!("overview-run-{id}");
        div()
            .debug_selector(move || selector.clone())
            .min_h(px(24.))
            .flex()
            .items_center()
            .gap_2()
            .child(crate::icons::icon("icons/error.svg", 11., color))
            .child(
                div()
                    .flex_none()
                    .max_w(px(280.))
                    .truncate()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(rgb(color))
                    .child(fl!("overview-run-failed", title = title)),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_color(rgb(theme.subtext()))
                    .child(message),
            )
            .when(!host.is_empty(), |line| {
                line.child(div().flex_none().text_color(rgb(theme.muted)).child(host))
            })
            .child(look.mono(presets::elapsed(at, now)).flex_none())
            .child(open)
            .child(dismiss)
    }
}
