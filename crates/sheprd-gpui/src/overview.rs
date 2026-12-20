//! The activity bar's Overview: one page across the window's body for what
//! needs the user on every host this window connects to. Recent failed
//! orchestrator runs show in a notice above the list (`runs`); agents waiting
//! on the user lead the list, then
//! finished ones ready for review, working agents by host, and idle ones.
//! Rows can be pinned, snoozed until a time, or settled as finished
//! (`marks`); agents that closed wait under Closed to be started again
//! (`closed`, `reopen`); a column beside the list shows each host's load
//! and ports, and folds away.
//!
//! A row says where its agent runs (`place`) and what it is doing; a click
//! shows it in the inspector beside the list (`inspector`), and the page
//! can show a board instead of the list (`board`) and one host's agents
//! alone (`filter`).
//!
//! The page also acts on agents without opening them: a blocked row shows
//! the end of its pane (`excerpt`), a follow-up waits for the agent to be
//! back at its prompt (`replies`), and several rows can be handled at once
//! (`selection`, `batch`). Recent alerts wait in a shelf of their own
//! (`alerts`).
//!
//! Everything it shows is already in the window: the endpoints' snapshots,
//! the orchestrator views' runs, the pull request prefetch, and the system
//! load and port monitors. Drawing reads that prepared state only.
// i18n: migrated

mod alerts;
mod answers;
mod batch;
mod board;
mod closed;
mod core;
mod excerpt;
mod filter;
mod hosts;
mod inputs;
mod inspector;
mod marks;
mod model;
#[cfg(feature = "integration-test")]
pub(crate) mod native;
mod notes;
mod place;
mod presets;
mod reopen;
mod replies;
mod row;
mod runs;
mod selection;
mod view;

#[cfg(test)]
pub(crate) mod tests;

pub(crate) use marks::Marks;
pub(crate) use model::{Key, Open, Row, Sections, State};
pub(crate) use replies::MAX_TEXT as MAX_REPLY;
// What the app badge, built where it is shown, reads of the user's marks.
#[cfg(any(target_os = "macos", target_os = "linux", windows, test))]
pub(crate) use {
    core::core_agent_key, marks::Hold, model::agent_key, presets::elapsed, selection::Pick,
};

use crate::{SheprdWindow, i18n::fl, sidebar::ActivityPanel};
use gpui::{prelude::*, *};
use std::{
    collections::{HashMap, HashSet},
    time::{Instant, SystemTime},
};

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("Invalid saved overview marks")]
    InvalidMarks,
    #[error("Cannot read saved overview marks: {0}")]
    Json(#[from] serde_json::Error),
    #[error("{0}")]
    ReopenRequest(#[source] std::sync::Arc<crate::Error>),
    #[error("Unexpected daemon response while opening the agent's tab")]
    ReopenResponse,
    #[error(transparent)]
    ReplyHost(crate::pane_move::Error),
    /// Herdr's own refusal: `code` is its wire code, `message` remote text.
    #[error("{message}")]
    ReplyRefused { code: String, message: String },
    #[error("Cannot reach herdr-core: {0}")]
    ReplyCore(#[source] sheprd_core_client::Error),
    #[error("The agent left its terminal before the reply was typed")]
    ReplyGone,
    #[error("Cannot run the host's herdr command: {0}")]
    ReplyScript(#[source] sheprd_client::Error),
}

/// Which inline reply surface currently owns the shared `inline_reply` draft,
/// keyed by [`selection::Pick`] so drafts never leak to another agent or across
/// twin agents sharing a checkout and name.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum InlineReplyOwner {
    Row(Pick),
    Drawer(Pick),
}

impl InlineReplyOwner {
    pub(super) fn pick(&self) -> &Pick {
        match self {
            Self::Row(pick) | Self::Drawer(pick) => pick,
        }
    }
}

/// The page's own state in a window.
pub(crate) struct Page {
    /// When each agent entered its state.
    since: model::Since,
    /// Host whose detail popover is open from the top Fleet Strip.
    host_popover: Option<String>,
    /// Filter search field in the command bar.
    search: Entity<crate::search_input::SearchInput>,
    /// Lowercased filter words from `search`; every word must match.
    search_words: Vec<String>,
    _search_changed: Subscription,
    /// Which status pill narrows the list.
    status_filter: filter::StatusFilter,
    /// How active rows are grouped in List mode.
    group_by: filter::GroupBy,
    /// Inline quick-reply input shared by blocked row strips and the bottom peek drawer.
    inline_reply: Entity<crate::search_input::SearchInput>,
    /// The surface and exact agent (`Pick`) that currently owns `inline_reply`.
    inline_reply_owner: Option<InlineReplyOwner>,
    _inline_reply_changed: Subscription,
    /// The row whose snooze menu is open.
    menu: Option<Key>,
    snoozed_open: bool,
    settled_open: bool,
    closed: closed::Closed,
    closed_open: bool,
    reopen: Option<reopen::Job>,
    scroll: ScrollHandle,
    /// What the page last drew from: the minute its elapsed times were
    /// counted in, the marks' revision, how many rows needed the user and
    /// worked, and the closed agents' revision, so the tick redraws only
    /// when one of them moves.
    drawn: (u64, u64, usize, usize, u64),
    /// When the latest row needing the user entered its state, on the last
    /// tick, so the bar's count can tell new from already seen.
    needing_since: Option<SystemTime>,
    /// Whether agents idle for over half an hour are unfolded.
    idle_open: bool,
    alerts_open: bool,
    /// How many alerts the page last drew from, across its hosts.
    alerts_drawn: u64,
    /// The end of each blocked agent's pane, while the page is shown.
    excerpts: Vec<excerpt::Excerpt>,
    /// What waiting chats ask, and the answers on their way to them.
    answers: answers::Answers,
    selection: selection::Selection,
    /// Whether the batch bar's snooze menu is open.
    batch_menu: bool,
    replies: replies::Replies,
    /// The agents the open reply dialog answers.
    reply_to: Vec<replies::Target>,
    /// What the rows were last rebuilt from.
    inputs: inputs::Inputs,
    /// Whether the page shows its board rather than its list.
    board: bool,
    /// The host whose rows alone the page shows, by endpoint id.
    host_filter: Option<String>,
    /// The row the bottom peek drawer shows, kept while it slides away.
    inspected: Option<Pick>,
    inspector: crate::motion::Toggle,
    /// Whether the peek drawer's snooze menu is open.
    inspector_menu: bool,
    /// The end of the inspected agent's pane.
    output: Option<excerpt::Excerpt>,
    /// The second `output` was last read in.
    output_read: u64,
    /// Failed runs the user dismissed this session, by run id.
    dismissed_runs: HashSet<String>,
    /// Whether hosts out of reach are listed in the Fleet Strip rather than
    /// folded into one pill.
    offline_open: bool,
}

impl Page {
    pub(crate) fn new(cx: &mut Context<SheprdWindow>) -> Self {
        let search = cx.new(|cx| {
            let mut input = crate::search_input::SearchInput::new(cx);
            input.set_placeholder_with(|| fl!("overview-search-placeholder"), cx);
            input.set_frameless(cx);
            input
        });
        let search_changed = cx.subscribe(
            &search,
            |this, input, _: &crate::search_input::Changed, cx| {
                this.overview.search_words = filter::words(input.read(cx).text());
                this.prune_overview_focus(cx);
                cx.notify();
            },
        );
        let inline_reply = cx.new(|cx| {
            let mut input = crate::search_input::SearchInput::new(cx);
            input.set_placeholder_with(|| fl!("overview-inline-when-free"), cx);
            input.set_frameless(cx);
            input
        });
        let inline_reply_changed = cx.subscribe(
            &inline_reply,
            |_, _, _: &crate::search_input::Changed, cx| {
                cx.notify();
            },
        );
        Self {
            since: Default::default(),
            host_popover: None,
            search,
            search_words: Vec::new(),
            _search_changed: search_changed,
            status_filter: filter::StatusFilter::All,
            group_by: filter::GroupBy::Status,
            inline_reply,
            inline_reply_owner: None,
            _inline_reply_changed: inline_reply_changed,
            menu: None,
            snoozed_open: false,
            settled_open: false,
            closed: Default::default(),
            closed_open: false,
            reopen: None,
            scroll: ScrollHandle::new(),
            drawn: (0, 0, 0, 0, 0),
            needing_since: None,
            idle_open: false,
            alerts_open: false,
            alerts_drawn: 0,
            excerpts: Vec::new(),
            answers: Default::default(),
            selection: Default::default(),
            batch_menu: false,
            replies: Default::default(),
            reply_to: Vec::new(),
            inputs: Default::default(),
            board: false,
            host_filter: None,
            inspected: None,
            inspector: Default::default(),
            inspector_menu: false,
            output: None,
            output_read: 0,
            dismissed_runs: HashSet::new(),
            offline_open: false,
        }
    }
}

impl SheprdWindow {
    /// Every row the page could list: each reachable host's agents, in
    /// sidebar order. Failed orchestrator runs are not agents; they show in
    /// a notice of their own (`runs`).
    pub(crate) fn overview_rows(&self, cx: &App) -> Vec<Row> {
        let mut rows = Vec::new();
        for (index, endpoint) in self.endpoints.iter().enumerate() {
            let live = if index == self.selected_endpoint {
                &self.live
            } else {
                &endpoint.live
            };
            // Each device's answers are its own: another host may have the
            // same checkout path and branch.
            let view = self.endpoint_pr_view(index);
            let pr = |key: &str, branch: &str| {
                view.as_ref()
                    .and_then(|view| self.menu.pr_cache.peek(view, key, branch))
                    .map(|pr| model::Pr {
                        number: pr.number,
                        checks: pr.checks_outcome(),
                    })
            };
            rows.extend(model::agent_rows(
                endpoint,
                live,
                &self.overview.since,
                pr,
                |agent| self.herdr_reading(index, agent).turn(),
                crate::notification_mutes::Mutes::any(cx),
            ));
            // This computer's Herdr 2 agents follow its Herdr 1 ones.
            if self.is_core_overview_host(&endpoint.id) {
                rows.extend(self.core_overview_rows(&self.overview.since));
            }
        }
        if !self
            .endpoints
            .iter()
            .any(|endpoint| self.is_core_overview_host(&endpoint.id))
        {
            rows.extend(self.core_overview_rows(&self.overview.since));
        }
        rows
    }

    pub(crate) fn overview_sections(&self, cx: &App) -> Sections {
        Sections::of(self.overview_rows(cx), Marks::of(cx), SystemTime::now())
    }

    /// What the rows read now, to compare with the last rebuild's.
    fn overview_inputs(&self, now: SystemTime, cx: &App) -> inputs::Inputs {
        let hosts = self.endpoints.iter().enumerate().map(|(index, endpoint)| {
            let live = if index == self.selected_endpoint {
                &self.live
            } else {
                &endpoint.live
            };
            (endpoint.enabled, live)
        });
        let revisions = (
            Marks::of(cx).map_or(0, Marks::revision),
            crate::notification_mutes::Mutes::of(cx)
                .map_or(0, crate::notification_mutes::Mutes::revision),
            self.overview.closed.revision(),
        );
        inputs::Inputs::new(hosts, revisions, now)
    }

    /// Runs every window tick: advances a reopen and, when the rows could
    /// have moved, notes agents that changed state or closed, wakes snoozes
    /// whose time came, and redraws the page or the bar's count when what
    /// they show moved.
    pub(crate) fn poll_overview(&mut self, cx: &mut Context<Self>) {
        self.poll_overview_at(SystemTime::now(), cx);
    }

    fn poll_overview_at(&mut self, now: SystemTime, cx: &mut Context<Self>) {
        // Panes draw between snapshots, so the inspector reads its pane
        // again each second, not each frame.
        let second = now
            .duration_since(SystemTime::UNIX_EPOCH)
            .map_or(0, |elapsed| elapsed.as_secs());
        if second != self.overview.output_read {
            self.overview.output_read = second;
            self.refresh_overview_output(cx);
        }
        // Chats move between snapshots too.
        self.refresh_overview_answers(Instant::now(), cx);
        if self.overview_inputs(now, cx) == self.overview.inputs {
            self.poll_overview_reopen(cx);
            return;
        }
        let core = self.observe_core_overview(now);
        let mut live: HashMap<&str, Vec<&str>> = HashMap::new();
        for (index, endpoint) in self.endpoints.iter().enumerate() {
            let state = if index == self.selected_endpoint {
                &self.live
            } else {
                &endpoint.live
            };
            let Some(snapshot) = state
                .snapshot
                .as_deref()
                .filter(|_| state.status.is_connected())
            else {
                continue;
            };
            for agent in &snapshot.agents {
                let status = self.herdr_reading(index, agent).turn();
                self.overview
                    .since
                    .observe_one(&endpoint.id, &agent.pane_id, status, now);
            }
            live.insert(
                &endpoint.id,
                snapshot
                    .agents
                    .iter()
                    .map(|agent| agent.pane_id.as_str())
                    .collect(),
            );
        }
        live.insert(core::ENDPOINT, core.iter().map(String::as_str).collect());
        self.overview.since.retain(&live);
        let rows = self.overview_rows(cx);
        for (index, endpoint) in self.endpoints.iter().enumerate() {
            let state = if index == self.selected_endpoint {
                &self.live
            } else {
                &endpoint.live
            };
            if let Some(snapshot) = state
                .snapshot
                .as_deref()
                .filter(|_| endpoint.enabled && state.status.is_connected())
            {
                self.overview
                    .closed
                    .observe(&endpoint.id, snapshot, &rows, now);
            }
        }
        self.observe_closed_core_agents(&rows, now, cx);
        let endpoints = &self.endpoints;
        self.overview.closed.retain_hosts(|id| {
            id == core::ENDPOINT || endpoints.iter().any(|endpoint| endpoint.id == id)
        });
        self.poll_overview_reopen(cx);
        self.poll_overview_replies(cx);
        self.refresh_overview_excerpts(&rows, cx);
        Marks::update(cx, |marks| {
            marks.wake(rows.iter().map(|row| (&row.key, row.state)), now)
        });
        let revision = Marks::of(cx).map_or(0, Marks::revision);
        let sections = Sections::of(rows, Marks::of(cx), now);
        let visible = self.overview_filter_sections(&sections);
        let visible_picks: Vec<_> = self
            .overview_displayed_active(&visible)
            .into_iter()
            .map(Row::pick)
            .collect();
        if self.overview.selection.retain(&visible_picks) {
            if self.overview.selection.is_empty() {
                self.overview.batch_menu = false;
            }
            cx.notify();
        }
        // An agent that closed takes its peek drawer and any draft with it.
        if self.overview.inspector.is_open() && self.inspected_row(&visible).is_none() {
            self.overview
                .inspector
                .set(false, crate::motion::now(), true);
            self.overview.inspected = None;
            self.overview.inspector_menu = false;
            if matches!(
                self.overview.inline_reply_owner,
                Some(InlineReplyOwner::Drawer(_))
            ) {
                self.clear_inline_overview_reply(cx);
            }
            cx.notify();
        }
        if let Some(owner) = &self.overview.inline_reply_owner
            && !visible.active(true).any(|row| row.pick() == *owner.pick())
        {
            self.clear_inline_overview_reply(cx);
            cx.notify();
        }
        let (needing, working) = (sections.needing(), sections.working.len());
        let minute = now
            .duration_since(SystemTime::UNIX_EPOCH)
            .map_or(0, |elapsed| elapsed.as_secs() / 60);
        let shown = self.activity_section() == Some(ActivityPanel::Overview);
        let drawn = (
            if shown { minute } else { 0 },
            revision,
            needing,
            working,
            self.overview.closed.revision(),
        );
        let needing_since = sections.needing_since();
        // After the work above, whose own changes to the marks and the
        // closed agents need no second pass.
        self.overview.inputs = self.overview_inputs(now, cx);
        if drawn != self.overview.drawn || needing_since != self.overview.needing_since {
            self.overview.drawn = drawn;
            self.overview.needing_since = needing_since;
            cx.notify();
        }
        let alerts = self.overview_alerts_revision();
        if alerts != self.overview.alerts_drawn {
            self.overview.alerts_drawn = alerts;
            if shown {
                cx.notify();
            }
        }
    }

    /// Reads the end of each blocked agent's pane while the page is shown.
    fn refresh_overview_excerpts(&mut self, rows: &[Row], cx: &mut Context<Self>) {
        if self.activity_section() != Some(ActivityPanel::Overview) {
            return;
        }
        let mut excerpts = Vec::new();
        for row in rows.iter().filter(|row| row.state == State::Blocked) {
            let Some((id, pane)) = row.pane() else {
                continue;
            };
            let Some((index, endpoint)) = self
                .endpoints
                .iter()
                .enumerate()
                .find(|(_, endpoint)| endpoint.id == id)
            else {
                continue;
            };
            let live = if index == self.selected_endpoint {
                &self.live
            } else {
                &endpoint.live
            };
            let Some(boot) = live.snapshot.as_deref().map(|s| s.boot_id.as_str()) else {
                continue;
            };
            let surface = live.surface.as_ref();
            if let Some(lines) =
                excerpt::of_pane(surface, &endpoint.last_seen, boot, pane, row.since)
            {
                excerpts.push(excerpt::Excerpt {
                    endpoint: id.to_owned(),
                    pane: pane.to_owned(),
                    lines,
                });
            }
        }
        if excerpts != self.overview.excerpts {
            self.overview.excerpts = excerpts;
            cx.notify();
        }
    }

    /// How many rows needed the user on the last tick, for the bar's count.
    pub(crate) fn overview_needing(&self) -> usize {
        self.overview.drawn.2
    }

    /// When the latest row [`Self::overview_needing`] counts entered its
    /// state, on the last tick.
    pub(crate) fn overview_needing_since(&self) -> Option<SystemTime> {
        self.overview.needing_since
    }

    /// How many agents were working on the last tick, which animates the
    /// bar's Overview icon.
    pub(crate) fn overview_working(&self) -> usize {
        self.overview.drawn.3
    }

    /// Whether the page is shown, so every host's load is sampled for the
    /// top Fleet Strip.
    pub(crate) fn overview_shown(&self) -> bool {
        self.activity_section() == Some(ActivityPanel::Overview)
    }

    /// Shows a row's agent: its pane among the terminals, or its herdr-core
    /// terminal.
    pub(crate) fn open_overview_row(
        &mut self,
        row: &Row,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.overview.menu = None;
        self.overview.selection.clear();
        self.overview.batch_menu = false;
        Marks::update(cx, |marks| marks.seen(&row.key));
        match &row.open {
            Open::Pane {
                endpoint,
                pane,
                tab,
                workspace,
            } => {
                // Read before navigating, which may switch devices.
                let on_screen = self.endpoints[self.selected_endpoint].id == *endpoint
                    && self
                        .browser_key()
                        .is_some_and(|(_, shown)| shown == *workspace);
                self.show_activity_panel(ActivityPanel::Workspaces, window, cx);
                self.activity.return_to = Some(ActivityPanel::Overview);
                self.navigate_endpoint(endpoint, crate::NavigationTarget::Pane(pane), cx);
                // An agent in the tab already focused moves nothing, so show
                // it here, as the Devices overview does.
                if on_screen {
                    self.terminal_focus_moved(tab, false, cx);
                }
                window.focus(&self.focus, cx);
            }
            Open::Core { tab, terminal } => {
                self.show_activity_panel(ActivityPanel::Workspaces, window, cx);
                self.activity.return_to = Some(ActivityPanel::Overview);
                self.open_core_overview_row(*tab, terminal, window, cx);
            }
        }
        cx.notify();
    }

    /// Shows the workspace a closed agent ran in.
    fn open_closed_agent(&mut self, id: u64, window: &mut Window, cx: &mut Context<Self>) {
        self.overview.menu = None;
        let Some(agent) = self.overview.closed.get(id).cloned() else {
            return;
        };
        let (endpoint, workspace) = match &agent.row.open {
            Open::Pane {
                endpoint,
                workspace,
                ..
            } => (endpoint, workspace),
            Open::Core { .. } => return self.open_closed_core_agent(&agent, window, cx),
        };
        let current = self.endpoints.iter().enumerate().any(|(index, host)| {
            let live = if index == self.selected_endpoint {
                &self.live
            } else {
                &host.live
            };
            host.id == *endpoint
                && host.enabled
                && live.status.is_connected()
                && live
                    .snapshot
                    .as_ref()
                    .is_some_and(|snapshot| snapshot.boot_id == agent.boot)
        });
        if !current {
            self.show_flash(
                crate::window::Flash::warning(fl!("overview-session-gone")),
                cx,
            );
            return;
        }
        self.show_activity_panel(ActivityPanel::Workspaces, window, cx);
        self.activity.return_to = Some(ActivityPanel::Overview);
        self.navigate_endpoint(endpoint, crate::NavigationTarget::Workspace(workspace), cx);
        window.focus(&self.focus, cx);
        cx.notify();
    }

    /// Whether a closed agent is being started again, which holds the
    /// connection's script slot.
    pub(crate) fn overview_reopening(&self) -> bool {
        self.overview.reopen.is_some()
    }

    fn mark_overview_row(&mut self, cx: &mut Context<Self>, f: impl FnOnce(&mut Marks) -> bool) {
        self.overview.menu = None;
        self.overview.batch_menu = false;
        self.overview.inspector_menu = false;
        Marks::update(cx, f);
        cx.notify();
    }
}
