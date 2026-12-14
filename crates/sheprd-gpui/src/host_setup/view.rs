//! The setup window: what each host lacks and how it would install, ticked
//! for the user to confirm; then each item's progress; then one sign-in at
//! a time; then what happened. It is a window of its own, so the main
//! window stays in use while hosts are read and set up.

use super::{
    Answer, HostRow, Progress, Read, Row, Run, Stage,
    plan::{Cell, Item, Method, Need, Wanted},
};
use crate::fonts::StyledFont;
use crate::{
    config::Theme,
    i18n::{Localize, fl},
    log_window::Appearance,
    toggles,
    window::main_window::MainWindow,
};
use gpui::{prelude::*, *};

const MARK: f32 = 14.;
/// The failure's red, as the host update pill draws it.
const FAILED: u32 = 0xe06c75;

actions!(host_setup, [Close]);

/// The window's own keys, bound with the app keymap so a config reload,
/// which replaces every binding, keeps them.
pub(crate) fn key_bindings() -> [KeyBinding; 1] {
    let close = if crate::controls::CTRL_SHORTCUTS {
        "ctrl-w"
    } else {
        "cmd-w"
    };
    [KeyBinding::new(close, Close, Some("HostSetupWindow"))]
}

#[derive(Default)]
struct Handle(Option<WindowHandle<HostSetupWindow>>);
impl Global for Handle {}

/// The setup window's view. Closing it drops the setup, which stops the
/// installs still running.
pub(crate) struct HostSetupWindow {
    pub(crate) run: Option<Run>,
    pub(super) next_id: u64,
    /// The main window that opened it, where sign-ins open.
    pub(super) origin: Option<MainWindow>,
    appearance: Appearance,
    caption: crate::caption::Caption,
    focus: FocusHandle,
    _appearance: Subscription,
}

/// Brings up the setup window, opening one that sets up `hosts` when none
/// is open. An open window whose setup ended starts again.
pub(super) fn open(
    hosts: Vec<HostRow>,
    roots: Vec<String>,
    origin: Option<MainWindow>,
    cx: &mut App,
) {
    crate::opening::settled(move |cx| open_settled(hosts, roots, origin, cx), cx);
}

fn open_settled(hosts: Vec<HostRow>, roots: Vec<String>, origin: Option<MainWindow>, cx: &mut App) {
    if let Some(handle) = cx.default_global::<Handle>().0 {
        let (again, roots_again, origin_again) = (hosts.clone(), roots.clone(), origin.clone());
        let shown = handle.update(cx, |this, window, cx| {
            if this.run.as_ref().is_none_or(|run| run.stage == Stage::Done) {
                this.origin = origin_again;
                this.start(again, roots_again, cx);
            }
            window.activate_window();
        });
        if shown.is_ok() {
            return;
        }
    }
    let bounds = Bounds::centered(None, size(px(760.), px(640.)), cx);
    crate::opening::window(
        crate::aux_window::options(bounds, size(px(480.), px(360.)), &fl!("host-setup-title")),
        move |window, cx| {
            crate::taskbar::mark(window, cx);
            cx.new(|cx| {
                let mut this = HostSetupWindow::new(window, origin, cx);
                this.start(hosts, roots, cx);
                this
            })
        },
        |opened, cx| match opened {
            Ok(handle) => cx.set_global(Handle(Some(handle))),
            Err(error) => tracing::error!(%error, "Unable to open the host setup window"),
        },
        cx,
    );
}

/// The setup in the open window, for tests.
#[cfg(test)]
pub(crate) fn opened(cx: &App) -> Option<WindowHandle<HostSetupWindow>> {
    cx.try_global::<Handle>().and_then(|handle| handle.0)
}

impl HostSetupWindow {
    pub(crate) fn new(
        window: &mut Window,
        origin: Option<MainWindow>,
        cx: &mut Context<Self>,
    ) -> Self {
        let focus = cx.focus_handle();
        window.focus(&focus, cx);
        let _appearance = cx.observe_global::<Appearance>(|this, cx| {
            this.appearance = cx.global::<Appearance>().clone();
            cx.notify();
        });
        Self {
            run: None,
            next_id: 0,
            origin,
            appearance: cx.default_global::<Appearance>().clone(),
            caption: Default::default(),
            focus,
            _appearance,
        }
    }
}

impl Render for HostSetupWindow {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.caption.sync(window, &self.appearance.theme);
        let header = crate::titlebar::header(&self.appearance.theme, window, |window, _| {
            window.remove_window();
        });
        let Appearance { config, theme } = &self.appearance;
        let root = div()
            .key_context("HostSetupWindow")
            .track_focus(&self.focus)
            .on_action(cx.listener(|_, _: &Close, window, _| window.remove_window()))
            .on_action(cx.listener(|_, action: &crate::RunCommand, window, cx| {
                crate::window::run_window_command(action.command, window, cx);
            }))
            .size_full()
            .flex()
            .flex_col()
            .bg(rgb(theme.background))
            .text_color(rgb(theme.foreground))
            .text_font(&config.ui)
            .text_size(px(config.ui.size))
            .line_height(px(config.ui.line_height()))
            .children(header);
        let Some(run) = &self.run else {
            return root;
        };
        let title = match run.stage {
            Stage::Checking | Stage::Review => fl!("host-setup-title"),
            Stage::Installing => fl!("host-setup-installing-title"),
            Stage::SignIn => fl!("host-setup-sign-in-title"),
            Stage::Done => fl!("host-setup-done-title"),
        };
        let heading = div()
            .flex_none()
            .px(px(16.))
            .pt(px(12.))
            .pb(px(4.))
            .flex()
            .flex_col()
            .gap(px(4.))
            .child(
                div()
                    .text_size(px(config.ui.size + 4.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(title),
            );
        let body = match run.stage {
            Stage::Checking | Stage::Review | Stage::Installing => {
                let heading = heading.child(muted(theme, summary(run)));
                root.child(heading).child(self.render_hosts(run, cx))
            }
            Stage::SignIn => root
                .child(heading)
                .child(render_sign_in(theme, run))
                .child(div().flex_1()),
            Stage::Done => root
                .child(heading)
                .child(render_done(theme, run))
                .child(div().flex_1()),
        };
        body.child(self.render_buttons(run, cx))
    }
}

impl HostSetupWindow {
    fn render_hosts(&self, run: &Run, cx: &mut Context<Self>) -> Stateful<Div> {
        let theme = &self.appearance.theme;
        let mut list = div()
            .id("host-setup-hosts")
            .debug_selector(|| "host-setup-hosts".into())
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .gap(px(10.))
            .px(px(16.))
            .py(px(8.));
        if run.hosts.is_empty() {
            return list.child(fl!("host-setup-no-hosts"));
        }
        let editable = matches!(run.stage, Stage::Checking | Stage::Review);
        for (index, host) in run.hosts.iter().enumerate() {
            list = list.child(self.render_host(index, host, run, editable, cx));
        }
        list.child(
            div()
                .text_color(rgb(theme.muted))
                .child(fl!("host-setup-note")),
        )
    }

    fn render_host(
        &self,
        index: usize,
        host: &HostRow,
        run: &Run,
        editable: bool,
        cx: &mut Context<Self>,
    ) -> Div {
        let theme = &self.appearance.theme;
        let status = match &host.read {
            Read::Waiting | Read::Reading => fl!("host-setup-reading"),
            Read::Failed(error) => fl!("host-setup-read-failed", error = error.localize()),
            Read::Ready(_) if host.rows.iter().all(|row| row.cell == Cell::Have) => {
                fl!("host-setup-host-ready")
            }
            Read::Ready(survey) => survey.system.clone(),
        };
        let mut block = div()
            .debug_selector(move || format!("host-setup-host-{index}"))
            .flex()
            .flex_col()
            .gap(px(2.))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .justify_between()
                    .gap(px(8.))
                    .child(
                        div()
                            .font_weight(FontWeight::MEDIUM)
                            .child(host.label.clone()),
                    )
                    .child(div().text_color(rgb(theme.muted)).child(status)),
            );
        for (at, row) in host.rows.iter().enumerate() {
            if row.cell != Cell::Have {
                let wanted = run.wanted.as_ref();
                block = block.child(self.render_row(index, at, row, wanted, editable, cx));
            }
        }
        block
    }

    fn render_row(
        &self,
        host: usize,
        at: usize,
        row: &Row,
        wanted: Option<&Wanted>,
        editable: bool,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let theme = &self.appearance.theme;
        let id = format!("host-setup-row-{host}-{at}");
        let detail = match (&row.progress, row.cell) {
            (Progress::Failed(error), _) => error.localize(),
            (Progress::Running, _) => fl!("host-setup-progress-running"),
            (Progress::Waiting, _) => fl!("host-setup-progress-waiting"),
            (Progress::Done, _) => fl!("host-setup-progress-done"),
            (Progress::Idle, Cell::Install(method)) => method_text(method),
            (Progress::Idle, Cell::Blocked(need)) => need_text(need),
            (Progress::Idle, Cell::Have) => fl!("host-setup-have"),
        };
        let failed = matches!(row.progress, Progress::Failed(_));
        let installable = matches!(row.cell, Cell::Install(_));
        let mark = if editable && installable {
            toggles::checkbox(theme, MARK, row.picked)
        } else {
            let icon = match row.progress {
                Progress::Done => Some("icons/check.svg"),
                Progress::Failed(_) => Some("icons/close.svg"),
                _ => None,
            };
            let color = if failed {
                theme.ink(FAILED)
            } else {
                theme.primary()
            };
            div()
                .size(px(MARK))
                .flex_none()
                .when_some(icon, |mark, icon| {
                    mark.child(svg().path(icon).size(px(MARK)).text_color(rgb(color)))
                })
        };
        let detail_color = if failed {
            theme.ink(FAILED)
        } else {
            theme.muted
        };
        div()
            .id(SharedString::from(id.clone()))
            .debug_selector(move || id.clone())
            .flex()
            .items_center()
            .gap(px(8.))
            .pl(px(4.))
            .rounded(px(crate::config::corners::SMALL))
            .child(mark)
            .child(div().flex_none().child(item_text(row.item, wanted)))
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .text_color(rgb(detail_color))
                    .child(detail),
            )
            .when(editable && installable, |row| {
                row.cursor_pointer()
                    .hover(|style| style.bg(rgb(theme.active)))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.toggle(host, at, cx);
                    }))
            })
    }

    fn render_buttons(&self, run: &Run, cx: &mut Context<Self>) -> Div {
        let theme = &self.appearance.theme;
        let mut buttons = div()
            .flex_none()
            .flex()
            .flex_wrap()
            .gap(px(8.))
            .px(px(16.))
            .py(px(12.))
            .border_t_1()
            .border_color(rgb(theme.active));
        match run.stage {
            Stage::Checking | Stage::Review => {
                let ready = run.stage == Stage::Review;
                let count = run.picked_count();
                let label = if count == 0 {
                    fl!("host-setup-continue")
                } else {
                    fl!("host-setup-install", count = count)
                };
                let confirm = button(theme, "host-setup-confirm", label, ready);
                buttons = buttons.child(confirm.when(ready, |button| {
                    button.on_click(cx.listener(|this, _, _, cx| this.confirm(cx)))
                }));
            }
            Stage::SignIn => {
                let checking = run
                    .asking()
                    .is_some_and(|asking| asking.answer == Answer::Checking);
                let check = button(theme, "host-setup-check", fl!("host-setup-check"), false);
                buttons = buttons
                    .child(
                        button(theme, "host-setup-open", fl!("host-setup-open"), true)
                            .on_click(cx.listener(|this, _, _, cx| this.open_sign_in(cx))),
                    )
                    .child(check.when(!checking, |button| {
                        button.on_click(cx.listener(|this, _, _, cx| this.check_sign_in(cx)))
                    }))
                    .child(
                        button(theme, "host-setup-skip", fl!("host-setup-skip"), false)
                            .on_click(cx.listener(|this, _, _, cx| this.skip_sign_in(false, cx))),
                    )
                    .child(
                        button(
                            theme,
                            "host-setup-skip-host",
                            fl!("host-setup-skip-host"),
                            false,
                        )
                        .on_click(cx.listener(|this, _, _, cx| this.skip_sign_in(true, cx))),
                    );
            }
            Stage::Installing | Stage::Done => {}
        }
        let close = if matches!(run.stage, Stage::Done | Stage::SignIn) {
            fl!("host-setup-close")
        } else {
            fl!("host-setup-cancel")
        };
        buttons.child(
            button(theme, "host-setup-close", close, false)
                .on_click(cx.listener(|_, _, window, _| window.remove_window())),
        )
    }
}

fn muted(theme: &Theme, text: String) -> Div {
    div().text_color(rgb(theme.muted)).child(text)
}

/// What the window reads from this computer, and how far reading went.
fn summary(run: &Run) -> String {
    let Some(wanted) = &run.wanted else {
        return fl!("host-setup-reading-local");
    };
    let (read, total) = run.read_count();
    if run.stage == Stage::Checking {
        return fl!("host-setup-reading-hosts", read = read, total = total);
    }
    // Agent names are product names, listed as they are.
    let agents = (wanted.agents.iter())
        .map(|agent| agent.label())
        .collect::<Vec<_>>()
        .join(", ");
    if agents.is_empty() {
        fl!(
            "host-setup-from-local-no-agents",
            repos = wanted.repos.len()
        )
    } else {
        fl!(
            "host-setup-from-local",
            agents = agents,
            repos = wanted.repos.len()
        )
    }
}

fn render_sign_in(theme: &Theme, run: &Run) -> Div {
    let Some(asking) = run.asking() else {
        return div();
    };
    let host = run.hosts[asking.host].label.as_str();
    let agent = asking.agent.label();
    let note = match asking.answer {
        Answer::Asked => fl!("host-setup-sign-in-asked", host = host),
        Answer::Opened => fl!("host-setup-sign-in-waiting", agent = agent, host = host),
        Answer::NotOpened => fl!("host-setup-sign-in-not-opened", host = host),
        Answer::Checking => fl!("host-setup-sign-in-checking"),
        Answer::NotYet => fl!("host-setup-sign-in-not-yet", agent = agent, host = host),
        Answer::Signed | Answer::Skipped => String::new(),
    };
    div()
        .debug_selector(|| "host-setup-sign-in".into())
        .flex()
        .flex_col()
        .gap(px(8.))
        .px(px(16.))
        .py(px(8.))
        .child(div().text_color(rgb(theme.muted)).child(fl!(
            "host-setup-sign-in-count",
            index = run.current + 1,
            total = run.sign_ins.len()
        )))
        .child(div().font_weight(FontWeight::MEDIUM).child(fl!(
            "host-setup-sign-in-heading",
            agent = agent,
            host = host
        )))
        .child(
            div()
                .px(px(6.))
                .py(px(2.))
                .rounded(px(crate::config::corners::SMALL))
                .bg(rgb(theme.active))
                .child(super::recipe::sign_in_command(asking.agent)),
        )
        .child(div().child(note))
}

fn render_done(theme: &Theme, run: &Run) -> Div {
    let mut body = div()
        .debug_selector(|| "host-setup-done".into())
        .flex()
        .flex_col()
        .gap(px(4.))
        .px(px(16.))
        .py(px(8.));
    if let Some(error) = &run.local_failed {
        return body.child(fl!("host-setup-local-failed", error = error.localize()));
    }
    let (installed, failed) = tally(run);
    let signed = (run.sign_ins.iter())
        .filter(|sign_in| sign_in.answer == Answer::Signed)
        .count();
    let skipped = run.sign_ins.len() - signed;
    body = body.child(fl!(
        "host-setup-done-body",
        installed = installed,
        failed = failed,
        signed = signed,
        skipped = skipped
    ));
    for host in &run.hosts {
        if let Read::Failed(error) = &host.read {
            body = body.child(div().text_color(rgb(theme.ink(FAILED))).child(fl!(
                "host-setup-done-unread",
                host = host.label.as_str(),
                error = error.localize()
            )));
        }
        for row in &host.rows {
            if let Progress::Failed(error) = &row.progress {
                body = body.child(div().text_color(rgb(theme.ink(FAILED))).child(fl!(
                    "host-setup-done-failure",
                    host = host.label.as_str(),
                    item = item_text(row.item, run.wanted.as_ref()),
                    error = error.localize()
                )));
            }
        }
    }
    body
}

/// How many items installed, and how many failed, counting a host that
/// could not be read as one failure: it got nothing.
pub(super) fn tally(run: &Run) -> (usize, usize) {
    let rows = run.hosts.iter().flat_map(|host| &host.rows);
    let installed = (rows.clone())
        .filter(|row| matches!(row.progress, Progress::Done))
        .count();
    let failed = rows
        .filter(|row| matches!(row.progress, Progress::Failed(_)))
        .count();
    let unread = (run.hosts.iter())
        .filter(|host| matches!(host.read, Read::Failed(_)))
        .count();
    (installed, failed + unread)
}

fn item_text(item: Item, wanted: Option<&Wanted>) -> String {
    match item {
        Item::Core => fl!("host-setup-item-core"),
        Item::Chats => fl!("host-setup-item-chats"),
        Item::Agent(agent) => agent.label().to_owned(),
        Item::Repo(index) => (wanted.and_then(|wanted| wanted.repos.get(index)))
            .map(|repo| repo.path.clone())
            .unwrap_or_default(),
    }
}

fn method_text(method: Method) -> String {
    match method {
        Method::Pinned => fl!("host-setup-method-pinned"),
        Method::Bundled => fl!("host-setup-method-bundled"),
        Method::Mise => fl!("host-setup-method-mise"),
        Method::Installer => fl!("host-setup-method-installer"),
        Method::Npm => fl!("host-setup-method-npm"),
        Method::Clone => fl!("host-setup-method-clone"),
    }
}

fn need_text(need: Need) -> String {
    match need {
        Need::Curl => fl!("host-setup-need-curl"),
        Need::NodeOrMise => fl!("host-setup-need-node"),
        Need::Git => fl!("host-setup-need-git"),
        Need::Folder => fl!("host-setup-need-folder"),
    }
}

fn button(theme: &Theme, id: &'static str, label: String, primary: bool) -> Stateful<Div> {
    div()
        .id(id)
        .debug_selector(move || id.into())
        .px(px(10.))
        .py(px(6.))
        .rounded(px(crate::config::corners::CONTROL))
        .when(primary, |button| button.bg(rgb(theme.active)))
        .when(!primary, |button| button.hover(|s| s.bg(rgb(theme.active))))
        .cursor_pointer()
        .child(label)
}
