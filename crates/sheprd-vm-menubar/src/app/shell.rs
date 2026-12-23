//! What a window shows: a sidebar with every machine and one page beside it,
//! Settings, or the menu bar panel.

use super::{
    machine_page::LiveScreen,
    screens::{HasScreens, Screens},
    settings_page::Pane,
    sheets::Sheet,
    theme::Palette,
    widgets::{Weight, button, icon, icon_button, state_dot},
    windows,
};
use chrono::Local;
use gpui::{
    AnyElement, App, ClickEvent, Context, Div, FocusHandle, Focusable, FontWeight, IntoElement,
    MouseButton, Render, Role, SharedString, Stateful, Task, Window, div, prelude::*, px,
};
use sheprd_machine_broker_client::protocol::History;
use sheprd_vm_menubar::{
    clock::{Clock, now_ms},
    controller::{MenuController, Ticket},
    model::{BrokerSnapshot, MenuAction, install},
    overview::{self, Driving, MachineView, timeline::GroupBy},
};
use std::{
    collections::{HashMap, HashSet},
    rc::Rc,
    sync::Arc,
    time::{Duration, Instant},
};

/// How often the window looks for what the worker published.
const TICK: Duration = Duration::from_millis(150);
/// How often "now" moves along the timeline.
const NOW_STEP_MS: u64 = 5_000;
/// What a change of settings is pending as.
const SETTINGS: &str = "settings/";
const TOAST: Duration = Duration::from_secs(4);
/// A failure takes longer to read.
const FAILED_TOAST: Duration = Duration::from_secs(9);

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Page {
    Overview,
    Machine(String),
    Images,
    Agents,
    Activity,
    /// A window of its own.
    Settings(Pane),
    /// The panel under the menu bar item.
    Panel,
}

/// Everything the pages draw, so a test can fill it without a broker.
#[derive(Clone, Debug)]
pub(crate) struct Data {
    pub(crate) snapshot: BrokerSnapshot,
    pub(crate) history: Option<Arc<History>>,
    pub(crate) now_ms: u64,
}

/// An action between its press and its end.
#[derive(Clone, Debug)]
pub(crate) struct Pending {
    pub(crate) label: &'static str,
    ticket: Ticket,
    /// The machine to open once it exists.
    makes: Option<String>,
}

/// A live screen's status line and size.
type LiveShown = (Option<&'static str>, Option<(u32, u32)>);

struct Toast {
    text: SharedString,
    failed: bool,
    until: Instant,
}

pub(crate) struct AppView {
    controller: Option<Rc<MenuController>>,
    pub(crate) data: Data,
    pub(crate) clock: Clock<Local>,
    pub(crate) page: Page,
    pub(crate) group_by: GroupBy,
    /// The timeline bar whose details show.
    pub(crate) selected_bar: Option<i64>,
    pub(crate) screens: Screens,
    /// The open machine page's screen.
    pub(crate) live: Option<LiveScreen>,
    /// What the page last drew of it, to draw again when it changes.
    live_shown: Option<LiveShown>,
    /// By machine, or empty for actions about all of them.
    pending: HashMap<String, Pending>,
    toast: Option<Toast>,
    /// What is open over the page.
    pub(crate) sheet: Option<Sheet>,
    /// Holds the keyboard while a sheet has no field of its own.
    pub(crate) sheet_focus: FocusHandle,
    /// What this window asked for, whose results it shows.
    asked: HashSet<Ticket>,
    /// Whether it said that quitting waits for machines.
    told_quitting: bool,
    /// Light or dark whatever the system has, for captures.
    pub(crate) dark: Option<bool>,
    pub(crate) focus: FocusHandle,
    _tick: Option<Task<()>>,
}

impl HasScreens for AppView {
    fn screens(&mut self) -> &mut Screens {
        &mut self.screens
    }
}

impl Focusable for AppView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl AppView {
    pub(crate) fn new(
        page: Page,
        controller: Rc<MenuController>,
        clock: Clock<Local>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        if page != Page::Panel {
            controller.watch_history(true);
        }
        let data = Data {
            snapshot: controller.snapshot(),
            history: controller.history(),
            now_ms: now_ms(),
        };
        let mut view = Self::with_data(data, clock, cx);
        view.page = page;
        view.controller = Some(controller);
        view._tick = Some(cx.spawn_in(window, async move |view, cx| {
            loop {
                cx.background_executor().timer(TICK).await;
                if view
                    .update_in(cx, |view, window, cx| view.tick(window, cx))
                    .is_err()
                {
                    break;
                }
            }
        }));
        view.tick(window, cx);
        view
    }

    /// A window over fixed data, which nothing refreshes.
    pub(crate) fn with_data(data: Data, clock: Clock<Local>, cx: &mut Context<Self>) -> Self {
        Self {
            controller: None,
            data,
            clock,
            page: Page::Overview,
            group_by: GroupBy::default(),
            selected_bar: None,
            screens: Screens::default(),
            live: None,
            live_shown: None,
            pending: HashMap::new(),
            toast: None,
            sheet: None,
            sheet_focus: cx.focus_handle(),
            asked: HashSet::new(),
            told_quitting: false,
            dark: None,
            focus: cx.focus_handle(),
            _tick: None,
        }
    }

    /// Picks up what the worker published. Never waits on it.
    fn tick(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(controller) = self.controller.clone() else {
            return;
        };
        let mut snapshot = controller.snapshot();
        if self.pending.contains_key(SETTINGS) {
            // The person sees what they chose until the broker has it too.
            let shown = &self.data.snapshot;
            snapshot.settings.clone_from(&shown.settings);
            snapshot.prefs = shown.prefs;
            snapshot.opens_at_login = shown.opens_at_login;
        }
        if snapshot != self.data.snapshot {
            self.data.snapshot = snapshot;
            cx.notify();
        }
        let history = controller.history();
        let same = match (&history, &self.data.history) {
            (Some(new), Some(old)) => Arc::ptr_eq(new, old) || new == old,
            (None, None) => true,
            _ => false,
        };
        if !same {
            self.data.history = history;
            cx.notify();
        }
        let now = now_ms();
        if now.abs_diff(self.data.now_ms) >= NOW_STEP_MS {
            self.data.now_ms = now;
            cx.notify();
        }

        let mut done = Vec::new();
        self.pending.retain(|_, pending| {
            let finished = controller.is_done(pending.ticket);
            if finished {
                done.push(pending.makes.take());
            }
            !finished
        });
        if !done.is_empty() {
            // What failed made nothing, and leaves the page as it is.
            let made = done
                .into_iter()
                .flatten()
                .find(|name| self.machine(name).is_some());
            if let Some(name) = made {
                self.open(Page::Machine(name), cx);
            }
            cx.notify();
        }
        if let Some(said) = controller.feedback()
            && self.asked.remove(&said.ticket)
        {
            self.say(said.text, said.failed, cx);
        }
        if controller.is_finishing() && !self.told_quitting {
            self.told_quitting = true;
            self.say(
                "Finishing work on your machines before quitting. Quit again to leave now.",
                false,
                cx,
            );
        }
        if self
            .toast
            .as_ref()
            .is_some_and(|toast| toast.until <= Instant::now())
        {
            self.toast = None;
            cx.notify();
        }

        // A machine deleted while its page was open leaves nothing to show.
        if let Page::Machine(name) = &self.page
            && self.data.snapshot.connected
            && self.machine(name).is_none()
        {
            self.page = Page::Overview;
            cx.notify();
        }

        self.follow_live(&controller, window, cx);
        // The open page has its own live screen; the small ones rest.
        let shown: Vec<String> = overview::machines(&self.data.snapshot)
            .into_iter()
            .filter(|machine| {
                matches!(self.page, Page::Overview | Page::Panel) && machine.is_running()
            })
            .map(|machine| machine.name)
            .collect();
        let mut screens = std::mem::take(&mut self.screens);
        screens.follow(&shown, controller.socket_path(), window, cx);
        screens.update(window, cx);
        self.screens = screens;
    }

    /// Keeps the live screen on the open page's machine while it runs.
    fn follow_live(
        &mut self,
        controller: &MenuController,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let wanted = match &self.page {
            Page::Machine(name) => self.machine(name).filter(MachineView::is_running),
            _ => None,
        };
        let shown = self.live.as_ref().map(LiveScreen::machine);
        if shown != wanted.as_ref().map(|machine| machine.name.as_str()) {
            self.live = wanted.and_then(|machine| {
                LiveScreen::open(
                    &machine.name,
                    controller.human_leases(),
                    controller.socket_path().to_owned(),
                    window,
                    cx,
                )
            });
            cx.notify();
        }
        if let Some(live) = &self.live {
            live.keep_up();
        }
        let line = self
            .live
            .as_ref()
            .map(|live| (live.status(), live.guest_size()));
        if line != self.live_shown {
            self.live_shown = line;
            cx.notify();
        }
    }

    pub(crate) fn machine(&self, name: &str) -> Option<MachineView> {
        overview::machines(&self.data.snapshot)
            .into_iter()
            .find(|machine| machine.name == name)
    }

    pub(crate) fn pending(&self, machine: &str) -> Option<&Pending> {
        self.pending.get(machine)
    }

    /// Hands `action` to the worker and shows it as under way at once.
    pub(crate) fn act(&mut self, action: MenuAction, cx: &mut Context<Self>) {
        let subject = action.subject();
        let makes = action.makes().map(str::to_owned);
        // One setting may follow another, and nothing holds up quitting.
        let waits = !action.is_setting() && !action.is_quit();
        if waits && self.pending.contains_key(&subject) {
            return;
        }
        self.data.snapshot.show(&action);
        let label = overview::doing(&action);
        let ticket = self
            .controller
            .as_ref()
            .map_or(Ticket::MAX, |controller| controller.dispatch(action));
        self.asked.insert(ticket);
        self.pending.insert(
            subject,
            Pending {
                label,
                ticket,
                makes,
            },
        );
        cx.notify();
    }

    pub(crate) fn say(
        &mut self,
        text: impl Into<SharedString>,
        failed: bool,
        cx: &mut Context<Self>,
    ) {
        let lasts = if failed { FAILED_TOAST } else { TOAST };
        self.toast = Some(Toast {
            text: text.into(),
            failed,
            until: Instant::now() + lasts,
        });
        cx.notify();
    }

    /// Shows `page`. The panel has none of its own: the main window opens.
    pub(crate) fn open(&mut self, page: Page, cx: &mut Context<Self>) {
        if self.is_panel() {
            cx.defer(|cx| windows::open_main(Some(page), cx));
            return;
        }
        self.page = page;
        cx.notify();
    }

    /// The machine's main button, showing its action while it runs.
    pub(crate) fn primary_button(
        &self,
        machine: &MachineView,
        colors: &Palette,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let id = SharedString::from(format!("primary-{}", machine.name));
        if let Some(pending) = self.pending(&machine.name) {
            return Some(
                button(id, None, pending.label, Weight::Plain, false, colors).into_any_element(),
            );
        }
        let primary = machine.primary()?;
        let icon = match primary {
            overview::Primary::Start | overview::Primary::Resume => Some("icons/play.svg"),
            overview::Primary::TakeOver => Some("icons/hand.svg"),
            overview::Primary::HandBack | overview::Primary::StopDriving => None,
        };
        let action = machine.action(primary);
        Some(
            button(
                id,
                icon,
                machine.primary_label(primary),
                Weight::Primary,
                true,
                colors,
            )
            .on_click(cx.listener(move |view, _: &ClickEvent, _, cx| {
                view.act(action.clone(), cx);
                // Driving needs the screen, which the panel only pictures.
                if let MenuAction::TakeOverVm(name) = &action
                    && view.is_panel()
                {
                    view.open(Page::Machine(name.clone()), cx);
                }
            }))
            .into_any_element(),
        )
    }

    fn sidebar(&self, colors: &Palette, cx: &mut Context<Self>) -> impl IntoElement {
        let heading = |title: &'static str| {
            div()
                .px(px(8.))
                .pt(px(14.))
                .pb(px(4.))
                .text_size(px(11.))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(colors.faint)
                .child(title)
        };
        let machines = overview::machines(&self.data.snapshot);
        div()
            .flex()
            .flex_col()
            .flex_none()
            .w(px(226.))
            .h_full()
            .bg(colors.side)
            .border_r_1()
            .border_color(colors.line)
            .child(title_strip("sidebar-title"))
            .child(
                div()
                    .id("sidebar")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .px(px(9.))
                    .child(
                        self.nav_row("nav-overview", Page::Overview, colors, cx)
                            .child(icon("icons/computer.svg", colors.sub))
                            .child("Overview"),
                    )
                    .child(heading("Machines"))
                    .children(
                        machines
                            .iter()
                            .map(|machine| self.machine_row(machine, colors, cx)),
                    )
                    .children(self.making(&machines, colors))
                    .when(machines.is_empty(), |list| {
                        list.child(div().px(px(8.)).py(px(6.)).text_color(colors.faint).child(
                            if self.data.snapshot.connected {
                                "None yet"
                            } else {
                                "Not connected"
                            },
                        ))
                    })
                    .child(
                        self.row("nav-new", false, colors)
                            .text_color(colors.sub)
                            .on_click(cx.listener(|view, _: &ClickEvent, window, cx| {
                                view.ask_new_machine(None, window, cx);
                            }))
                            .child(icon("icons/plus.svg", colors.sub))
                            .child("New machine"),
                    )
                    .child(heading("Manage"))
                    .children(
                        [
                            ("nav-images", Page::Images, "icons/library.svg", "Images"),
                            ("nav-agents", Page::Agents, "icons/plug.svg", "Agents"),
                            (
                                "nav-activity",
                                Page::Activity,
                                "icons/pulse.svg",
                                "Activity",
                            ),
                        ]
                        .into_iter()
                        .map(|(id, page, path, label)| {
                            self.nav_row(id, page, colors, cx)
                                .child(icon(path, colors.sub))
                                .child(label)
                        }),
                    ),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .pl(px(16.))
                    .pr(px(10.))
                    .py(px(8.))
                    .border_t_1()
                    .border_color(colors.line)
                    .text_size(px(12.))
                    .text_color(colors.sub)
                    .child(overview::slots_label(&self.data.snapshot))
                    .child(
                        icon_button(
                            "settings",
                            "icons/settings.svg",
                            "Settings",
                            Weight::Plain,
                            colors,
                        )
                        .on_click(cx.listener(
                            |_, _: &ClickEvent, _, cx| {
                                cx.defer(windows::open_settings);
                            },
                        )),
                    ),
            )
    }

    pub(crate) fn nav_row(
        &self,
        id: impl Into<SharedString>,
        page: Page,
        colors: &Palette,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        self.row(id, self.page == page, colors)
            .on_click(cx.listener(move |view, _: &ClickEvent, _, cx| view.open(page.clone(), cx)))
    }

    /// Machines on their way, which the broker does not list yet.
    fn making(&self, machines: &[MachineView], colors: &Palette) -> Vec<Div> {
        let known = |name: &str| machines.iter().any(|machine| machine.name == name);
        let mut coming: Vec<(String, String)> = self
            .pending
            .values()
            .filter_map(|pending| Some((pending.makes.clone()?, pending.label.to_owned())))
            .collect();
        if let Some(install) = self.data.snapshot.install.as_ref().filter(|i| i.running()) {
            let label = match install::share(install) {
                Some(share) if install.percent.is_some() => {
                    format!("Installing, {:.0}%", share * 100.)
                }
                Some(share) => format!("Downloading, {:.0}%", share * 100.),
                None => "Installing…".to_owned(),
            };
            coming.push((install.machine.clone(), label));
        }
        coming.sort();
        coming
            .into_iter()
            .filter(|(name, _)| !known(name))
            .map(|(name, label)| {
                div()
                    .flex()
                    .items_center()
                    .gap(px(9.))
                    .px(px(9.))
                    .py(px(7.))
                    .child(
                        div()
                            .flex_none()
                            .size(px(8.))
                            .rounded_full()
                            .bg(colors.need),
                    )
                    .child(
                        div().min_w_0().child(div().truncate().child(name)).child(
                            div()
                                .truncate()
                                .text_size(px(11.))
                                .text_color(colors.sub)
                                .child(label),
                        ),
                    )
            })
            .collect()
    }

    fn row(&self, id: impl Into<SharedString>, on: bool, colors: &Palette) -> Stateful<Div> {
        let (hover, ring) = (colors.hover, colors.agent);
        div()
            .id(id.into())
            .role(Role::Button)
            .aria_selected(on)
            .tab_index(0)
            .flex()
            .items_center()
            .gap(px(9.))
            .px(px(8.))
            .py(px(6.))
            .rounded(super::theme::RADIUS)
            .border_1()
            .border_color(gpui::transparent_black())
            .focus_visible(move |style| style.border_color(ring))
            .cursor_pointer()
            .when(on, |row| row.bg(colors.selected))
            .when(!on, |row| row.hover(move |style| style.bg(hover)))
    }

    fn machine_row(
        &self,
        machine: &MachineView,
        colors: &Palette,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let place = machine.who.as_ref().and_then(|who| who.place_label());
        let mark = machine.who.as_ref().map(|who| {
            let path = if who.kind == Driving::NeedsYou {
                "icons/hand.svg"
            } else {
                who.icon
            };
            icon(path, colors.driving(who.kind).0)
        });
        self.nav_row(
            format!("nav-machine-{}", machine.name),
            Page::Machine(machine.name.clone()),
            colors,
            cx,
        )
        .aria_label(format!("{}, {}", machine.name, machine.who_label()))
        .child(state_dot(machine, colors))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .child(div().truncate().child(machine.name.clone()))
                .children(place.map(|place| {
                    div()
                        .truncate()
                        .text_size(px(11.))
                        .text_color(colors.sub)
                        .child(place)
                })),
        )
        .children(mark)
    }

    fn main_window(&mut self, page: Page, colors: &Palette, cx: &mut Context<Self>) -> Div {
        let content = match page {
            Page::Machine(name) => self.machine_page(&name, colors, cx),
            Page::Images => self.images_page(colors, cx),
            Page::Agents => self.agents_list(colors, cx).into_any_element(),
            Page::Activity => self.activity(None, 200, colors).into_any_element(),
            Page::Overview | Page::Settings(_) | Page::Panel => self.overview_page(colors, cx),
        };
        div()
            .flex()
            .size_full()
            .child(self.sidebar(colors, cx))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .child(self.header(colors, cx))
                    .child(
                        div()
                            .id("page")
                            .flex_1()
                            .min_h_0()
                            .overflow_y_scroll()
                            .px(px(20.))
                            .pt(px(4.))
                            .pb(px(22.))
                            .child(content),
                    ),
            )
    }

    fn header(&self, colors: &Palette, cx: &mut Context<Self>) -> impl IntoElement {
        let title = match &self.page {
            Page::Overview => "Overview".to_owned(),
            Page::Machine(name) => name.clone(),
            Page::Images => "Images".to_owned(),
            Page::Agents => "Agents".to_owned(),
            Page::Activity => "Activity".to_owned(),
            Page::Settings(_) | Page::Panel => String::new(),
        };
        let machine = match &self.page {
            Page::Machine(name) => self.machine(name),
            _ => None,
        };
        let buttons = match &self.page {
            Page::Overview => vec![self.new_button(colors, cx), self.kill_button(colors, cx)],
            Page::Images => vec![self.new_button(colors, cx)],
            Page::Agents => vec![self.kill_button(colors, cx)],
            Page::Machine(_) | Page::Activity | Page::Settings(_) | Page::Panel => Vec::new(),
        };
        title_strip("page-title")
            .px(px(20.))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_size(px(17.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(title),
            )
            .children(machine.into_iter().flat_map(|machine| {
                self.primary_button(&machine, colors, cx)
                    .into_iter()
                    .chain(self.power_buttons(&machine, colors, cx))
                    .collect::<Vec<_>>()
            }))
            .children(buttons)
    }

    fn new_button(&self, colors: &Palette, cx: &mut Context<Self>) -> Stateful<Div> {
        let connected = self.data.snapshot.connected;
        button(
            "new-machine",
            Some("icons/plus.svg"),
            "New machine",
            Weight::Plain,
            connected,
            colors,
        )
        .when(connected, |button| {
            button.on_click(cx.listener(|view, _: &ClickEvent, window, cx| {
                view.ask_new_machine(None, window, cx);
            }))
        })
    }

    fn kill_button(&self, colors: &Palette, cx: &mut Context<Self>) -> Stateful<Div> {
        let label = self.pending("").map(|pending| pending.label);
        button(
            "disconnect-all",
            Some("icons/plug.svg"),
            label.unwrap_or("Disconnect all agents"),
            Weight::Danger,
            label.is_none(),
            colors,
        )
        .when(label.is_none(), |button| {
            button.on_click(cx.listener(|view, _: &ClickEvent, window, cx| {
                view.ask_disconnect(window, cx);
            }))
        })
    }

    fn power_buttons(
        &self,
        machine: &MachineView,
        colors: &Palette,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        if !machine.is_running() || self.pending(&machine.name).is_some() {
            return Vec::new();
        }
        let name = machine.name.clone();
        [
            (
                "suspend",
                "icons/pause.svg",
                "Suspend",
                MenuAction::SuspendVm(name.clone()),
            ),
            (
                "shut-down",
                "icons/stop.svg",
                "Shut down",
                MenuAction::StopVm { name, force: false },
            ),
        ]
        .into_iter()
        .map(|(id, path, label, action)| {
            icon_button(id, path, label, Weight::Plain, colors)
                .on_click(
                    cx.listener(move |view, _: &ClickEvent, _, cx| view.act(action.clone(), cx)),
                )
                .into_any_element()
        })
        .collect()
    }

    fn toast(&self, colors: &Palette, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        let toast = self.toast.as_ref()?;
        Some(
            div()
                .absolute()
                .bottom(px(20.))
                .left_0()
                .right_0()
                .flex()
                .justify_center()
                .child(
                    div()
                        .id("toast")
                        .role(Role::Status)
                        .aria_label(toast.text.clone())
                        .occlude()
                        .max_w(px(520.))
                        .px(px(14.))
                        .py(px(9.))
                        .rounded(px(8.))
                        .shadow_lg()
                        .bg(if toast.failed {
                            colors.danger
                        } else {
                            colors.ink
                        })
                        .text_color(colors.window)
                        .cursor_pointer()
                        .child(toast.text.clone())
                        .on_click(cx.listener(|view, _: &ClickEvent, _, cx| {
                            view.toast = None;
                            cx.notify();
                        })),
                ),
        )
    }
}

/// The strip level with the window's buttons, which moves the window.
pub(crate) fn title_strip(id: &'static str) -> Stateful<Div> {
    div()
        .id(id)
        .flex()
        .flex_none()
        .items_center()
        .gap(px(10.))
        .h(px(50.))
        .on_mouse_down(MouseButton::Left, |event, window, _| {
            if event.click_count == 2 {
                window.titlebar_double_click();
            } else {
                window.start_window_move();
            }
        })
}

impl Render for AppView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let colors = self.dark.map_or_else(|| Palette::of(window), Palette::new);
        let panel = self.is_panel();
        let content = match self.page.clone() {
            Page::Panel => self.panel(&colors, cx),
            Page::Settings(pane) => self.settings_window(pane, &colors, cx).into_any_element(),
            page => self.main_window(page, &colors, cx).into_any_element(),
        };
        div()
            .id("sheprd-vm")
            .track_focus(&self.focus)
            .key_context("SheprdVm")
            .relative()
            .size_full()
            .when(!panel, |window| window.bg(colors.window))
            .text_color(colors.ink)
            .text_size(px(13.))
            .child(content)
            .children(self.sheet_view(&colors, cx))
            .children(self.toast(&colors, cx))
    }
}

/// Words where a page has nothing to list.
pub(crate) fn empty(text: impl Into<SharedString>, colors: &Palette) -> Div {
    div().py(px(12.)).text_color(colors.sub).child(text.into())
}
