//! The panel's state: which agent is chosen, what its keys do, and how it
//! moves on once one is answered.
// i18n: migrated

use super::{
    Shown,
    items::{Item, Kind, gather},
};
use crate::{
    agent_answers::{Given, Outbox, Request},
    config::{FontConfig, Theme},
    i18n::{Localize, fl},
    overview::Pick,
    sidebar::Indicators,
    window::main_window::MainWindow,
};
use gpui::*;
use std::time::{Duration, Instant};

/// How often the windows are read while the panel is open.
const POLL: Duration = Duration::from_millis(150);
/// How long an answered agent stays in view at least, saying so, before the
/// next one. It stays for as long as its answer can be taken back.
pub(super) const SETTLE: Duration = Duration::from_millis(700);
/// How long what came up by itself takes no answer: a press already on its
/// way was meant for what was there before.
pub(super) const ARRIVING: Duration = Duration::from_millis(600);

/// The looks of the window the panel answers for.
#[derive(Clone, PartialEq)]
pub(super) struct Style {
    pub theme: Theme,
    pub ui: FontConfig,
    pub mono: FontConfig,
    pub indicators: Indicators,
}

/// What was just done for an agent, shown in place for [`SETTLE`].
pub(super) struct Done {
    pub item: Item,
    /// Which of its choices.
    pub choice: usize,
    at: Instant,
}

pub(crate) struct Panel {
    pub(super) items: Vec<Item>,
    /// The answer each of them has on its way, when last read.
    answered: Vec<Option<Given>>,
    pub(super) working: usize,
    pub(super) selected: Option<Pick>,
    pub(super) done: Option<Done>,
    /// When what the right side asks last changed by itself.
    pub(super) arrived: Option<Instant>,
    /// Why the last press did nothing.
    pub(super) notice: Option<String>,
    pub(super) style: Option<Style>,
    pub(super) focus: FocusHandle,
    pub(super) list: ScrollHandle,
    pub(super) detail: ScrollHandle,
    /// It had the keyboard, so losing it closes the panel.
    active: bool,
    _activation: Subscription,
    _poll: Option<Task<()>>,
}

impl Panel {
    pub(super) fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let mut panel = Self::empty(window, cx);
        panel.refresh(Instant::now(), cx);
        // What it opens on was not there to press a key for.
        panel.arrived = Some(Instant::now());
        panel._poll = Some(cx.spawn_in(window, async move |this, cx| {
            loop {
                cx.background_executor().timer(POLL).await;
                let open = this.update_in(cx, |this, window, cx| {
                    // The app quits with its last window, which is not this
                    // one.
                    if MainWindow::all(cx).is_empty() {
                        this.close(window, cx);
                        return;
                    }
                    if this.refresh(Instant::now(), cx) {
                        cx.notify();
                    }
                });
                if open.is_err() {
                    return;
                }
            }
        }));
        panel
    }

    /// One that reads no window, for captures and tests.
    pub(super) fn empty(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let focus = cx.focus_handle();
        window.focus(&focus, cx);
        let activation = cx.observe_window_activation(window, |this, window, cx| {
            if window.is_window_active() {
                this.active = true;
            } else if this.active {
                this.close(window, cx);
            }
        });
        Self {
            items: Vec::new(),
            answered: Vec::new(),
            working: 0,
            selected: None,
            done: None,
            arrived: None,
            notice: None,
            style: None,
            focus,
            list: ScrollHandle::new(),
            detail: ScrollHandle::new(),
            active: window.is_window_active(),
            _activation: activation,
            _poll: None,
        }
    }

    pub(super) fn close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        cx.set_global(Shown::Closed);
        window.remove_window();
    }

    /// Reads the windows again. True when the panel shows something else.
    pub(super) fn refresh(&mut self, now: Instant, cx: &mut Context<Self>) -> bool {
        let style = MainWindow::all(cx)
            .first()
            .and_then(|main| main.read(cx).ok())
            .map(|view| {
                let look = view.overview_look(cx);
                Style {
                    theme: look.theme.clone(),
                    ui: look.ui.clone(),
                    mono: look.mono.clone(),
                    indicators: look.indicators,
                }
            });
        let (items, working) = gather(cx);
        let changed = style != self.style || working != self.working;
        self.style = style;
        self.working = working;
        self.take(items, now, cx) || changed
    }

    /// Shows `items`, and moves on from an answered agent once it had its
    /// moment. True when something changed.
    pub(super) fn take(&mut self, mut items: Vec<Item>, now: Instant, cx: &App) -> bool {
        let was = self
            .position()
            .map(|at| (at, self.items[at].kind.clone(), self.selected.clone()));
        let mut settled = false;
        // Its answer did not go out, and why, when the user did not take it
        // back.
        let mut back: Option<Option<String>> = None;
        if let Some(done) = &self.done {
            let given = match &done.item.kind {
                Kind::Asks(request) => {
                    let given = Outbox::given(request, cx);
                    if given.is_none() {
                        back = Some(Outbox::dropped(request, cx));
                    }
                    given
                }
                _ => None,
            };
            if back.is_some() {
                self.done = None;
            } else if given.is_some_and(|given| given.held)
                || now.saturating_duration_since(done.at) < SETTLE
            {
                // It may be gone, or ask something else, by now.
                let pick = done.item.pick();
                match items.iter_mut().find(|item| item.pick() == pick) {
                    Some(item) => *item = done.item.clone(),
                    None => {
                        let at = was.as_ref().map_or(0, |(at, ..)| *at).min(items.len());
                        items.insert(at, done.item.clone());
                    }
                }
            } else {
                self.done = None;
                settled = true;
            }
        }
        // An answer its chat never took gives the choices back by itself, and
        // one held says Sending… until it goes out.
        let answered: Vec<Option<Given>> = items.iter().map(|item| given(item, cx)).collect();
        let mut changed = settled || items != self.items || answered != self.answered;
        self.items = items;
        self.answered = answered;
        if settled || self.position().is_none() {
            let from = was.as_ref().map_or(0, |(at, ..)| *at);
            self.selected = self.next_open(from, cx);
        }
        let is = self.position().map(|at| &self.items[at].kind);
        let before = was.as_ref().map(|(_, kind, _)| kind);
        let moved = was.as_ref().and_then(|(.., pick)| pick.as_ref()) != self.selected.as_ref();
        if moved || is != before || back.is_some() {
            self.arrived = Some(now);
            // Of another agent by now, its window alone says it.
            self.notice = back.flatten().filter(|_| !moved);
            self.detail.set_offset(Point::default());
            changed = true;
        } else if self
            .arrived
            .is_some_and(|at| now.saturating_duration_since(at) >= ARRIVING)
        {
            // Its choices are no longer dimmed.
            self.arrived = None;
            changed = true;
        }
        changed
    }

    /// Where the chosen agent is in the list.
    pub(super) fn position(&self) -> Option<usize> {
        let selected = self.selected.as_ref()?;
        self.items.iter().position(|item| item.pick() == *selected)
    }

    /// The agent to show next, from place `from` around: one still waiting,
    /// else one that finished.
    fn next_open(&self, from: usize, cx: &App) -> Option<Pick> {
        let count = self.items.len();
        let around = || (0..count).map(|step| &self.items[(from + step) % count]);
        around()
            .find(|item| item.waiting() && !answered(item, cx))
            .or_else(|| around().find(|item| !item.waiting()))
            .or_else(|| around().next())
            .map(Item::pick)
    }

    pub(super) fn select(&mut self, pick: Pick, cx: &mut Context<Self>) {
        if self.selected.as_ref() != Some(&pick) {
            self.selected = Some(pick);
            // The pause was for the agent answered before, not this one, and
            // an answer still held goes on without it.
            self.done = None;
            // The user chose it, so its choices can be pressed at once.
            self.arrived = None;
            self.notice = None;
            self.detail.set_offset(Point::default());
            if let Some(at) = self.position() {
                self.list.scroll_to_item(at);
            }
        }
        cx.notify();
    }

    fn step(&mut self, down: bool, cx: &mut Context<Self>) {
        let Some(last) = self.items.len().checked_sub(1) else {
            return;
        };
        let at = match (self.position(), down) {
            (None, _) => 0,
            (Some(at), true) => (at + 1).min(last),
            (Some(at), false) => at.saturating_sub(1),
        };
        let pick = self.items[at].pick();
        self.select(pick, cx);
    }

    /// Whether the choices on the right take a press.
    pub(super) fn takes_choice(&self, now: Instant, cx: &App) -> bool {
        self.done.is_none()
            && self
                .arrived
                .is_none_or(|at| now.saturating_duration_since(at) >= ARRIVING)
            && self
                .position()
                .is_some_and(|at| !answered(&self.items[at], cx))
    }

    /// Does what choice `index` of the chosen agent says.
    pub(super) fn choose(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        let now = Instant::now();
        let Some(item) = self.position().map(|at| self.items[at].clone()) else {
            return;
        };
        if !self.takes_choice(now, cx) || index >= item.choices().len() {
            return;
        }
        let sent = match &item.kind {
            Kind::Asks(request) if !request.answers.is_empty() => {
                self.answer(&item, request, index, cx)
            }
            Kind::Finished(Some(steps)) => self
                .main(&item, cx)
                .and_then(|main| {
                    main.update(cx, |view, _, cx| view.send_inbox_step(steps, index, cx))
                        .ok()
                })
                .unwrap_or(false)
                .then_some(())
                .ok_or_else(|| fl!("inbox-moved-on")),
            _ => return self.open(window, cx),
        };
        match sent {
            Ok(()) => {
                self.notice = None;
                self.done = Some(Done {
                    item,
                    choice: index,
                    at: now,
                });
            }
            Err(notice) => {
                self.refresh(now, cx);
                self.notice = Some(notice);
            }
        }
        cx.notify();
    }

    fn answer(
        &self,
        item: &Item,
        request: &Request,
        index: usize,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        let sent = self
            .main(item, cx)
            .map(|main| main.update(cx, |view, _, cx| view.give_answer(request, index, cx)));
        match sent {
            Some(Ok(Ok(true))) => Ok(()),
            Some(Ok(Err(error))) => Err(error.localize()),
            // It asks something else by now, or its window closed.
            _ => Err(fl!("inbox-moved-on")),
        }
    }

    /// Takes back the chosen agent's answer, or else the last one held, and
    /// shows what it was for. False when every answer went out.
    pub(super) fn undo(&mut self, cx: &mut Context<Self>) -> bool {
        let chosen = match self.position().map(|at| &self.items[at].kind) {
            Some(Kind::Asks(request)) => Outbox::undo(Some(&request.clone()), cx),
            _ => None,
        };
        let Some(request) = chosen.or_else(|| Outbox::undo(None, cx)) else {
            return false;
        };
        self.done = None;
        let asks = |item: &&Item| matches!(&item.kind, Kind::Asks(asked) if *asked == request);
        if let Some(item) = self.items.iter().find(asks) {
            self.selected = Some(item.pick());
        }
        // A second press on Undo must not pick the answer that replaced it.
        self.arrived = Some(Instant::now());
        self.notice = None;
        cx.notify();
        true
    }

    fn main(&self, item: &Item, cx: &App) -> Option<MainWindow> {
        MainWindow::all(cx)
            .into_iter()
            .find(|main| main.window_id() == item.window)
    }

    /// Shows the chosen agent in its window, and closes the panel.
    pub(super) fn open(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(item) = self.position().map(|at| self.items[at].clone()) else {
            return;
        };
        if let Some(main) = self.main(&item, cx) {
            cx.activate(true);
            let _ = main.update(cx, |view, window, cx| {
                window.activate_window();
                view.open_overview_row(&item.row, window, cx);
            });
        }
        self.close(window, cx);
    }

    pub(super) fn key_down(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let keystroke = &event.keystroke;
        if crate::keymap::secondary(&keystroke.modifiers) && keystroke.key == "w" {
            cx.stop_propagation();
            return self.close(window, cx);
        }
        if keystroke.modifiers.modified() {
            return;
        }
        match keystroke.key.as_str() {
            // Held, it must not take an answer back and close at once.
            "escape" if event.is_held => {}
            "escape" => {
                if !self.undo(cx) {
                    self.close(window, cx);
                }
            }
            "down" | "j" => self.step(true, cx),
            "up" | "k" => self.step(false, cx),
            // A held key repeats: it must not act on what comes up next.
            _ if event.is_held => {}
            "enter" => self.open(window, cx),
            key => {
                let Some(index) = key.parse::<usize>().ok().and_then(|n| n.checked_sub(1)) else {
                    return;
                };
                self.choose(index, window, cx);
            }
        }
        cx.stop_propagation();
    }
}

/// The answer on its way to `item`'s request.
fn given(item: &Item, cx: &App) -> Option<Given> {
    match &item.kind {
        Kind::Asks(request) => Outbox::given(request, cx),
        _ => None,
    }
}

/// Whether an answer to `item`'s request is on its way.
pub(super) fn answered(item: &Item, cx: &App) -> bool {
    given(item, cx).is_some()
}

impl Focusable for Panel {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}
