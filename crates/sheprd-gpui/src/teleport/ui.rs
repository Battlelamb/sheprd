//! The Teleport dialog: choose a destination, review, and follow the move.
//!
//! Each phase runs on its own named thread, never the UI thread, and reports
//! through a channel the window drains on its tick. Dismissing the dialog
//! cancels discovery and review; a move in progress keeps going and reports
//! its outcome as a flash, because stopping halfway would strand work.

use super::text;
mod files;
mod projects;
mod recovery;
mod unclaimed;
use crate::teleport::{
    error::{Error, Step},
    job::{
        self, Action, Candidate, GitHubAccess, HostRepositories, Outcome, Place, Review, Source,
    },
    marks::{Destination as MarkDestination, Mark},
    remote::MatchReason,
};
use crate::{
    NavigationTarget, SheprdWindow,
    browser::{Location, Scope, Store},
    i18n::{errors::Localize, fl},
    menu::Page,
    progress::{self, Progress},
    window::Flash,
};
use files::Scan;
use gpui::{prelude::*, *};
use sheprd_backend::TerminalBackend;
use sheprd_session::Keeper;
use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    time::{Duration, Instant},
};
use unclaimed::Unclaimed;

enum Event {
    Projects(Vec<Candidate>),
    Scanned(Result<crate::teleport::ignored::Files, Error>),
    Reviewed(Result<Box<(Candidate, Review)>, Error>),
    Step(Step),
    Moved(Result<Outcome, Error>),
}

enum Stage {
    Choosing,
    Projects(Vec<Candidate>),
    Reviewing(Place),
    Ready(Candidate, Box<Review>),
    Moving(Candidate, Option<Step>),
    Failed(String),
}

/// How long the window keeps steering to a teleported workspace.
const FOLLOW_FOR: Duration = Duration::from_secs(20);
const FOLLOW_RETRY: Duration = Duration::from_millis(750);

/// The workspace a finished teleport should end up focused on, or the pane
/// a moved pane landed in.
pub(crate) struct Follow {
    endpoint_id: String,
    workspace_id: String,
    pane_id: Option<String>,
    until: Instant,
    next: Option<Instant>,
}

impl Follow {
    pub(crate) fn new(endpoint_id: String, workspace_id: String) -> Self {
        Self {
            endpoint_id,
            workspace_id,
            pane_id: None,
            until: Instant::now() + FOLLOW_FOR,
            next: None,
        }
    }

    /// Follow to `pane_id` in `workspace_id`, which need not be its active tab.
    pub(crate) fn pane(endpoint_id: String, workspace_id: String, pane_id: String) -> Self {
        Self {
            pane_id: Some(pane_id),
            ..Self::new(endpoint_id, workspace_id)
        }
    }
}

pub(crate) struct Teleport {
    source: Source,
    label: String,
    /// Every host the worktree could go to, listed without probing any.
    hosts: Vec<HostRepositories>,
    stage: Stage,
    scan: Scan,
    from_command: bool,
    /// The highlighted host or project. Nothing is chosen for the user: a move to the
    /// wrong machine is costly, so the list starts without a selection.
    selected: Option<usize>,
    cancelled: Arc<AtomicBool>,
    events: mpsc::Receiver<Event>,
    /// The app's Herdr 2 tabs moving with the workspace, and the panes
    /// that move, closed here once the move has stopped their terminals.
    closing: Vec<(crate::browser::TabId, sheprd_session::panes::Panes)>,
    /// The move got past stopping the source's programs.
    retired: bool,
}

impl Drop for Teleport {
    fn drop(&mut self) {
        // A move is never abandoned halfway; see the module comment.
        if !self.moving() {
            self.cancelled.store(true, Ordering::Release);
        }
    }
}

/// Run `work` on a dedicated thread with a fresh cancellation flag.
fn spawn(
    work: impl FnOnce(&mpsc::Sender<Event>, &AtomicBool) + Send + 'static,
) -> (Arc<AtomicBool>, mpsc::Receiver<Event>) {
    let (sender, receiver) = mpsc::channel();
    let cancelled = Arc::new(AtomicBool::new(false));
    let flag = cancelled.clone();
    let spawned = std::thread::Builder::new()
        .name("herdr-teleport".into())
        .spawn(move || work(&sender, &flag));
    if let Err(error) = spawned {
        tracing::warn!(%error, "could not start the teleport worker");
    }
    (cancelled, receiver)
}

impl Teleport {
    /// How far a running teleport is, for the taskbar; `None` while the
    /// dialog waits on the user or after it failed.
    #[cfg(any(windows, test))]
    pub(crate) fn progress(&self) -> Option<Progress> {
        match &self.stage {
            Stage::Ready(..) if matches!(self.scan, Scan::Pending) => Some(Progress::Busy),
            Stage::Reviewing(_) => Some(Progress::Busy),
            Stage::Moving(_, step) => Some(Progress::Working(step.map_or(0., Step::progress))),
            Stage::Choosing | Stage::Projects(_) | Stage::Ready(..) | Stage::Failed(_) => None,
        }
    }

    /// Opens on the host list at once: which repository a host has, if any,
    /// is only looked up for the host chosen.
    pub(crate) fn start(source: Source, label: String, hosts: Vec<HostRepositories>) -> Self {
        let (_, events) = mpsc::channel();
        Self {
            source,
            label,
            hosts,
            stage: Stage::Choosing,
            scan: Scan::Idle,
            from_command: false,
            selected: None,
            cancelled: Arc::new(AtomicBool::new(false)),
            events,
            closing: Vec::new(),
            retired: false,
        }
    }

    /// Closes `tabs` once a move has stopped their terminals.
    pub(crate) fn closing(
        mut self,
        tabs: Vec<(crate::browser::TabId, sheprd_session::panes::Panes)>,
    ) -> Self {
        self.closing = tabs;
        self
    }

    /// The Herdr 2 tabs to close now that the move is over: those it
    /// stopped every terminal of, else none. `now` gives a tab's panes
    /// today. The window drops ended panes by itself, so a tab with fewer
    /// panes still closes; one split during the move holds a terminal that
    /// did not move and stays open with it.
    fn closed_tabs(
        &mut self,
        finished: bool,
        now: impl Fn(crate::browser::TabId) -> Option<sheprd_session::panes::Panes>,
    ) -> Vec<crate::browser::TabId> {
        if !finished && !self.retired {
            return Vec::new();
        }
        unclaimed::moved_tabs(std::mem::take(&mut self.closing), now)
    }

    /// The workspace being moved, for the tests that open Teleport, which
    /// host scripts limit to Linux and macOS.
    #[cfg(all(test, any(target_os = "linux", target_os = "macos")))]
    pub(crate) fn source_for_test(&self) -> &Source {
        &self.source
    }

    #[cfg(test)]
    pub(crate) fn reviewing(&self) -> bool {
        matches!(self.stage, Stage::Reviewing(_))
    }

    /// Turn a review into a move that has reached `Step::Fetch`, without
    /// running either.
    #[cfg(test)]
    pub(crate) fn fetching(&mut self) {
        let Stage::Reviewing(place) = &self.stage else {
            return;
        };
        let candidate = Candidate {
            place: place.clone(),
            destination: job::Destination::Arrive(crate::teleport::provision::Arrival::Clone {
                path: "/tmp/repo".into(),
            }),
            origin: None,
            lands_in: Keeper::Herdr1,
        };
        self.cancelled.store(true, Ordering::Release);
        self.stage = Stage::Moving(candidate, Some(Step::Fetch));
    }

    pub(crate) fn moving(&self) -> bool {
        matches!(self.stage, Stage::Moving(..))
    }

    fn restart(&mut self, work: impl FnOnce(&mpsc::Sender<Event>, &AtomicBool) + Send + 'static) {
        self.cancelled.store(true, Ordering::Release);
        let (cancelled, events) = spawn(work);
        self.cancelled = cancelled;
        self.events = events;
    }

    /// Whether `endpoint_id` is among the hosts the work could move to.
    pub(crate) fn offers(&self, endpoint_id: &str) -> bool {
        self.hosts
            .iter()
            .any(|host| host.place.endpoint_id == endpoint_id)
    }

    pub(crate) fn review_from_command(&mut self, endpoint_id: &str) {
        self.from_command = true;
        self.review_host(endpoint_id);
    }

    fn needs_focus(&self) -> bool {
        matches!(self.stage, Stage::Ready(..)) && (self.from_command || self.includes_files())
    }

    /// Choose the host `endpoint_id` and start its review at once.
    pub(crate) fn review_host(&mut self, endpoint_id: &str) {
        self.selected = self
            .hosts
            .iter()
            .position(|host| host.place.endpoint_id == endpoint_id);
        self.review();
    }

    /// Starts the move. Should its window close first, `unclaimed` takes
    /// what the app still has to do once it finishes, with the `scope` the
    /// destination's tabs belong in.
    fn teleport(&mut self, unclaimed: Unclaimed, scope: Scope, source_scope: Scope) {
        let Stage::Ready(candidate, review) = &self.stage else {
            return;
        };
        let (candidate, review) = (candidate.clone(), review.clone());
        let source = self.source.clone();
        let target = candidate.clone();
        let handover = unclaimed::Handover {
            scope,
            closing: self.closing.clone(),
            source: source.clone(),
            source_scope,
        };
        self.restart(move |sender, cancelled| {
            let result = job::run(
                &source,
                &target,
                &review,
                |step| {
                    let _ = sender.send(Event::Step(step));
                },
                |outcome| recovery::persist(&handover.scope, outcome),
                cancelled,
            );
            unclaimed::deliver(sender, result, handover, &unclaimed);
        });
        self.stage = Stage::Moving(candidate, None);
    }

    /// Apply finished work. Returns a completed move's outcome once.
    fn poll(&mut self) -> (bool, Option<Result<Outcome, Error>>) {
        let mut changed = false;
        loop {
            let event = match self.events.try_recv() {
                Ok(event) => event,
                Err(mpsc::TryRecvError::Disconnected) if matches!(self.scan, Scan::Pending) => {
                    self.scan = Scan::Failed(Error::WorkerStopped.localize());
                    changed = true;
                    break;
                }
                Err(_) => break,
            };
            changed = true;
            match event {
                Event::Projects(projects) => {
                    self.stage = Stage::Projects(projects);
                    self.selected = None;
                }
                Event::Scanned(result) => {
                    if let Stage::Ready(_, review) = &mut self.stage {
                        self.scan = match result {
                            Ok(files) => {
                                review.ignored = files;
                                Scan::Ready
                            }
                            Err(error) => Scan::Failed(error.localize()),
                        };
                    }
                }
                Event::Reviewed(Ok(reviewed)) => {
                    let (candidate, review) = *reviewed;
                    if let Stage::Reviewing(_) = &self.stage {
                        self.stage = Stage::Ready(candidate, Box::new(review));
                    }
                }
                Event::Step(step) => {
                    if let Stage::Moving(_, current) = &mut self.stage {
                        *current = Some(step);
                    }
                }
                Event::Moved(result) => {
                    self.retired = result.as_ref().is_ok_and(|outcome| outcome.source_retired);
                    if let Err(error) = &result {
                        self.stage = Stage::Failed(error.localize());
                    }
                    return (true, Some(result));
                }
                Event::Reviewed(Err(error)) => {
                    self.stage = Stage::Failed(error.localize());
                }
            }
        }
        (changed, None)
    }

    fn destination_label(&self) -> Option<&str> {
        match &self.stage {
            Stage::Reviewing(place) => Some(&place.label),
            Stage::Ready(c, _) | Stage::Moving(c, _) => Some(&c.place.label),
            _ => None,
        }
    }
}

impl SheprdWindow {
    pub(crate) fn poll_teleport(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.recover_teleport_arrivals(window, cx);
        self.claim_teleports(window, cx);
        if self.teleport_marks.poll() {
            cx.notify();
        }
        self.follow_teleport(cx);
        let open = self.menu.page == Some(Page::Teleport);
        let Some(teleport) = &mut self.teleport else {
            return;
        };
        // Closing the dialog abandons discovery and review, but not a move.
        if !open && !teleport.moving() {
            self.teleport = None;
            return;
        }
        let (changed, finished) = teleport.poll();
        let Some(result) = finished else {
            if changed {
                cx.notify();
            }
            return;
        };
        let destination = teleport.destination_label().unwrap_or_default().to_owned();
        let source = teleport.source.clone();
        let store = cx.try_global::<Store>();
        let panes = |tab| match store?.get(tab)?.location.as_ref()? {
            Location::CoreTerminal { panes, .. } => Some(panes.clone()),
            _ => None,
        };
        // Past stopping its programs, a kept source keeps one idle shell.
        let retired = teleport.retired;
        let closed = teleport.closed_tabs(retired, panes);
        for tab in closed {
            self.close_browser_tab(tab, window, cx);
        }
        if retired {
            let scope = self.endpoint_scope(&source.place.endpoint_id);
            self.retire_kept_source(&source, scope, cx);
        }
        let outcome = match result {
            Ok(outcome) => outcome,
            Err(error) if !open => {
                self.teleport = None;
                self.show_flash(
                    Flash::warning(fl!("teleport-failed", error = error.localize())),
                    cx,
                );
                return;
            }
            Err(_) => return cx.notify(),
        };
        self.teleport = None;
        if open {
            self.dismiss_menu(window, cx);
        }
        for warning in &outcome.warnings {
            tracing::warn!(%warning, "teleport");
        }
        let scope = self.endpoint_scope(&outcome.endpoint_id);
        let Some(workspace) = self.settle_teleport(&outcome, &scope, window, cx) else {
            return;
        };
        // The checkout left behind is marked; the one the work came back to,
        // if any, no longer is.
        self.teleport_marks
            .remove(&outcome.endpoint_id, &outcome.repo_key, &outcome.branch);
        if outcome.source_retired {
            self.teleport_marks.add(Mark {
                endpoint: source.place.endpoint_id.clone(),
                repo_key: source.repo_key.clone(),
                branch: outcome.branch.clone(),
                destination: MarkDestination {
                    endpoint: outcome.endpoint_id.clone(),
                    label: destination.clone(),
                    repo_key: outcome.repo_key.clone(),
                    workspace_id: workspace.clone(),
                },
            });
        }
        let flash = match outcome.warnings.first() {
            None => Flash::success(fl!("teleport-done", host = destination.as_str())),
            Some(first) => Flash::warning(fl!(
                "teleport-done-warnings",
                host = destination.as_str(),
                count = outcome.warnings.len(),
                first = text::warning(first)
            )),
        };
        self.show_flash(flash, cx);
        self.teleport_follow = Some(Follow::new(outcome.endpoint_id, workspace));
        self.follow_teleport(cx);
    }

    /// Keep steering to the teleported workspace until it is focused: the
    /// host may still be connecting, its snapshot may not list the workspace
    /// yet, or a menu may be open. Gives up after a short while, so it never
    /// fights the user for long.
    fn follow_teleport(&mut self, cx: &mut Context<Self>) {
        let Some(follow) = &mut self.teleport_follow else {
            return;
        };
        let now = Instant::now();
        if now >= follow.until {
            self.teleport_follow = None;
            return;
        }
        if self.menu.page.is_some() || follow.next.is_some_and(|next| now < next) {
            return;
        }
        follow.next = Some(now + FOLLOW_RETRY);
        let (endpoint, workspace) = (follow.endpoint_id.clone(), follow.workspace_id.clone());
        let pane = follow.pane_id.clone();
        let target = match &pane {
            Some(pane) => NavigationTarget::Pane(pane.as_str()),
            None => NavigationTarget::Workspace(workspace.as_str()),
        };
        if self.endpoints[self.selected_endpoint].id != endpoint {
            self.navigate_endpoint(&endpoint, target, cx);
            return;
        }
        // A workspace the app keeps needs no daemon to list it.
        if pane.is_none() && self.focus_kept_workspace(&workspace, cx) {
            self.teleport_follow = None;
            return;
        }
        let Some(snapshot) = &self.live.snapshot else {
            return;
        };
        let (focused, listed) = match &pane {
            Some(pane) => (
                snapshot.focused_pane_id.as_deref() == Some(pane.as_str()),
                snapshot.panes.iter().any(|p| p.pane_id == *pane),
            ),
            None => (
                snapshot.focused_workspace_id.as_deref() == Some(workspace.as_str()),
                snapshot
                    .workspaces
                    .iter()
                    .any(|w| w.workspace_id == workspace),
            ),
        };
        if focused {
            self.teleport_follow = None;
            return;
        }
        if listed && self.pending_navigation.is_none() {
            self.navigate(target, cx);
        }
    }

    pub(crate) fn teleport_key(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        cx.stop_propagation();
        window.prevent_default();
        let Some(teleport) = &mut self.teleport else {
            self.dismiss_menu(window, cx);
            return;
        };
        match event.keystroke.key.as_str() {
            "escape" => self.dismiss_menu(window, cx),
            "up" | "down" => {
                let count = match &teleport.stage {
                    Stage::Choosing => teleport.hosts.len(),
                    Stage::Projects(projects) => projects.len(),
                    _ => 0,
                };
                if count > 0 {
                    let up = event.keystroke.key == "up";
                    teleport.selected = Some(match teleport.selected {
                        None if up => count - 1,
                        None => 0,
                        Some(index) if up => (index + count - 1) % count,
                        Some(index) => (index + 1) % count,
                    });
                    cx.notify();
                }
            }
            "enter" if !teleport.needs_focus() => self.submit_teleport(window, cx),
            _ => {}
        }
    }

    fn submit_teleport(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let room = cx.try_global::<Store>().map_or(usize::MAX, Store::room);
        let unclaimed = cx.default_global::<Unclaimed>().clone();
        let destination = match self.teleport.as_ref().map(|teleport| &teleport.stage) {
            Some(Stage::Ready(candidate, _)) => {
                Some(self.endpoint_scope(&candidate.place.endpoint_id))
            }
            _ => None,
        };
        let source_scope = self
            .teleport
            .as_ref()
            .map(|teleport| self.endpoint_scope(&teleport.source.place.endpoint_id));
        let Some(teleport) = &mut self.teleport else {
            return;
        };
        match &teleport.stage {
            Stage::Choosing | Stage::Projects(_) => teleport.review(),
            Stage::Ready(candidate, review) => {
                if !teleport.can_confirm() {
                    return;
                }
                let (Some(destination), Some(source_scope)) = (destination, source_scope) else {
                    return;
                };
                // A move into a new workspace the app keeps must find room
                // for it before the source stops; once the move ends, a
                // full list would leave its programs with no tab.
                let new_kept = candidate.lands_in == Keeper::App
                    && !matches!(candidate.destination, job::Destination::Reclaim { .. });
                let refused = cx
                    .try_global::<Store>()
                    .and_then(|store| store.room_refusal(&destination));
                if let Some(refused) = refused.filter(|_| new_kept) {
                    self.show_flash(crate::core_terminals::refused_workspace(refused), cx);
                    return;
                }
                // The tabs rebuilt in Herdr 2 must all open once the move
                // ends, when the source's own Herdr 2 tabs have closed: a
                // program without a tab would run unseen. A kept source
                // takes one more, for the idle shell it keeps.
                let kept_source = usize::from(matches!(
                    teleport.source.keeping,
                    crate::teleport::Keeping::App { .. }
                ));
                let opening = review
                    .tabs
                    .iter()
                    .filter(|tab| tab.into != TerminalBackend::Herdr)
                    .count()
                    + kept_source;
                if opening > room.saturating_add(teleport.closing.len()) {
                    let flash = fl!("teleport-too-many-tabs", count = opening);
                    self.show_flash(Flash::warning(flash), cx);
                    return;
                }
                teleport.teleport(unclaimed, destination, source_scope);
            }
            Stage::Failed(_) => {
                self.teleport = None;
                self.dismiss_menu(window, cx);
                return;
            }
            _ => return,
        }
        cx.notify();
    }

    pub(crate) fn render_teleport(&self, cx: &mut Context<Self>) -> Div {
        let Some(teleport) = &self.teleport else {
            return div();
        };
        let theme = &self.theme;
        let font = &self.config.ui;
        let muted = rgb(theme.muted);
        let subtext = rgb(theme.subtext());
        let danger = crate::menu::danger(theme);
        let bar = |progress| {
            progress::bar(
                "teleport-progress",
                progress,
                crate::menu::accent(theme).into(),
                rgb(theme.active).into(),
            )
        };
        let line = |text: String| div().min_w_0().child(text);
        let mut body = div().flex().flex_col().gap(px(8.)).px(px(16.)).py(px(12.));
        let (primary, armed) = match &teleport.stage {
            Stage::Choosing => {
                if teleport.hosts.is_empty() {
                    body = body.child(line(fl!("teleport-no-hosts")));
                }
                for (index, host) in teleport.hosts.iter().enumerate() {
                    let selected = teleport.selected == Some(index);
                    // A connected host's snapshot came with the list; the
                    // others are reached over SSH once chosen.
                    let connected = host.repositories.is_some();
                    let detail = if connected {
                        fl!("teleport-host-connected")
                    } else {
                        fl!("teleport-host-ssh")
                    };
                    body = body.child(
                        div()
                            .id(("teleport-host", index))
                            .debug_selector(move || format!("teleport-host-{index}"))
                            .px(px(10.))
                            .py(px(6.))
                            .rounded(px(crate::config::corners::CONTROL))
                            .cursor_pointer()
                            .when(selected, |row| row.bg(rgb(theme.active)))
                            .hover(|row| row.bg(rgb(theme.active)))
                            .flex()
                            .items_center()
                            .gap(px(10.))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .child(
                                        div()
                                            .truncate()
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .child(host.place.label.clone()),
                                    )
                                    .child(div().text_color(muted).child(detail)),
                            )
                            // The same online dot as the Devices list and the
                            // sidebar's host headers.
                            .child(
                                div()
                                    .debug_selector(move || format!("teleport-host-dot-{index}"))
                                    .size(px(7.))
                                    .flex_none()
                                    .rounded_full()
                                    .bg(rgb(if connected {
                                        crate::menu::online(theme)
                                    } else {
                                        theme.muted
                                    })),
                            )
                            .on_click(cx.listener(move |this, _, window, cx| {
                                cx.stop_propagation();
                                if let Some(teleport) = &mut this.teleport
                                    && matches!(teleport.stage, Stage::Choosing)
                                {
                                    teleport.selected = Some(index);
                                    this.submit_teleport(window, cx);
                                }
                            })),
                    );
                }
                (fl!("teleport-review"), teleport.selected.is_some())
            }
            Stage::Projects(projects) => {
                body = body.child(self.render_projects(projects, teleport.selected, cx));
                (fl!("teleport-review"), teleport.selected.is_some())
            }
            Stage::Reviewing(place) => {
                body = body.child(bar(Progress::Busy)).child(
                    line(fl!("teleport-checking", host = place.label.as_str())).text_color(muted),
                );
                (fl!("teleport-title"), false)
            }
            Stage::Ready(candidate, review) => {
                let state = &review.state;
                body = body
                    .child(line(text::destination(candidate)).font_weight(FontWeight::SEMIBOLD))
                    .child(line(fl!(
                        "teleport-state",
                        branch = review.branch.as_str(),
                        unpushed = state.unpushed,
                        changed = state.changed,
                        untracked = state.untracked
                    )));
                if let job::Destination::Open { repository, .. } = &candidate.destination {
                    body = body.child(line(repository.key.clone()).text_color(muted));
                }
                match review.github {
                    GitHubAccess::Direct => {}
                    GitHubAccess::Token => {
                        body = body.child(line(fl!(
                            "teleport-github-token",
                            host = candidate.place.label.as_str()
                        )));
                    }
                    GitHubAccess::Unavailable => {
                        body = body.child(
                            line(fl!(
                                "teleport-github-unavailable",
                                host = candidate.place.label.as_str()
                            ))
                            .text_color(danger),
                        );
                    }
                }
                if review.reason == Some(MatchReason::Name) {
                    body = body.child(line(fl!("teleport-name-only")).text_color(danger));
                }
                body = body.child(self.render_ignored_files(&teleport.scan, review, cx));
                for (index, tab) in review.tabs.iter().enumerate() {
                    let number = index + 1;
                    let mut title = match &tab.label {
                        None => fl!("teleport-tab", number = number),
                        Some(label) => {
                            fl!(
                                "teleport-tab-labeled",
                                number = number,
                                label = label.as_str()
                            )
                        }
                    };
                    match tab.into {
                        TerminalBackend::Herdr => {}
                        TerminalBackend::Core => title = fl!("teleport-tab-herdr-2", tab = title),
                        TerminalBackend::Tmux => title = fl!("teleport-tab-tmux", tab = title),
                    }
                    body = body.child(
                        div()
                            .pt(px(4.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(title),
                    );
                    for pane in &tab.panes {
                        let missing = matches!(pane.action, Action::Missing(_));
                        body = body.child(
                            div()
                                .pl(px(12.))
                                .truncate()
                                .when(missing, |row| row.text_color(danger))
                                .child(text::pane(&pane.work, &pane.action)),
                        );
                    }
                }
                body = body.child(line(fl!("teleport-left-behind")).text_color(subtext));
                let primary = match candidate.destination {
                    job::Destination::Arrive(crate::teleport::provision::Arrival::Clone {
                        ..
                    }) => fl!("teleport-add-project"),
                    _ => fl!("teleport-title"),
                };
                (primary, teleport.can_confirm())
            }
            Stage::Moving(candidate, step) => {
                body = body
                    .child(line(fl!(
                        "teleport-moving-to",
                        host = candidate.place.label.as_str()
                    )))
                    .child(bar(Progress::Working(step.map_or(0., Step::progress))))
                    .child(
                        line(text::step(*step))
                            .debug_selector(|| "teleport-step".into())
                            .text_color(muted),
                    )
                    .child(line(fl!("teleport-keeps-moving")).text_color(subtext));
                (fl!("teleport-moving"), false)
            }
            Stage::Failed(error) => {
                body = body
                    .child(
                        line(error.clone())
                            .debug_selector(|| "teleport-error".into())
                            .text_color(danger),
                    )
                    .child(line(fl!("teleport-source-closes-later")).text_color(subtext));
                (fl!("teleport-close"), true)
            }
        };
        let button = |id: &'static str| {
            div()
                .id(id)
                .debug_selector(move || id.into())
                .px(px(12.))
                .py(px(6.))
                .rounded(px(crate::config::corners::CONTROL))
                .border_1()
                .cursor_pointer()
        };
        div()
            .flex()
            .flex_col()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .px(px(16.))
                    .py(px(12.))
                    .border_b_1()
                    .border_color(rgb(theme.active))
                    .child(
                        svg()
                            .path("icons/teleport.svg")
                            .size(px(16.))
                            .flex_none()
                            .text_color(muted),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .flex_1()
                            .min_w_0()
                            .child(
                                div()
                                    .text_size(px(font.size * 1.35))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(fl!("teleport-title")),
                            )
                            .child(div().truncate().text_color(muted).child(fl!(
                                "teleport-subtitle",
                                project = teleport.source.repo_label.as_str(),
                                worktree = teleport.label.as_str(),
                                host = teleport.source.place.label.as_str()
                            ))),
                    ),
            )
            .child(
                div()
                    .id("teleport-body")
                    .max_h(px(420.))
                    .overflow_y_scroll()
                    .child(body),
            )
            .child(
                div()
                    .flex()
                    .justify_end()
                    .gap(px(8.))
                    .px(px(16.))
                    .py(px(12.))
                    .border_t_1()
                    .border_color(rgb(theme.active))
                    .when(
                        matches!(teleport.stage, Stage::Projects(_) | Stage::Ready(..)),
                        |footer| {
                            footer.child(
                                button("teleport-back")
                                    .border_color(rgb(theme.active))
                                    .hover(|button| button.bg(rgb(theme.active)))
                                    .child(fl!("teleport-change-host"))
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        cx.stop_propagation();
                                        if let Some(teleport) = &mut this.teleport {
                                            teleport.choose_again();
                                            window.focus(&this.menu.focus, cx);
                                            cx.notify();
                                        }
                                    })),
                            )
                        },
                    )
                    .child(
                        button("teleport-cancel")
                            .border_color(rgb(theme.active))
                            .hover(|button| button.bg(rgb(theme.active)))
                            .child(if teleport.moving() {
                                fl!("teleport-hide")
                            } else {
                                fl!("teleport-cancel")
                            })
                            .on_click(cx.listener(|this, _, window, cx| {
                                cx.stop_propagation();
                                this.dismiss_menu(window, cx);
                            })),
                    )
                    .child(
                        button("teleport-submit")
                            .border_color(if armed {
                                rgb(theme.foreground)
                            } else {
                                rgb(theme.active)
                            })
                            .text_color(if armed { rgb(theme.foreground) } else { muted })
                            .when(armed && teleport.needs_focus(), |button| {
                                self.explicit_confirmation(button)
                            })
                            .child(primary)
                            .when(!armed, |button| {
                                button.opacity(0.4).cursor(CursorStyle::OperationNotAllowed)
                            })
                            .when(armed, |button| {
                                button.bg(rgb(theme.active)).on_click(cx.listener(
                                    |this, _, window, cx| {
                                        cx.stop_propagation();
                                        this.submit_teleport(window, cx);
                                    },
                                ))
                            }),
                    ),
            )
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests;
