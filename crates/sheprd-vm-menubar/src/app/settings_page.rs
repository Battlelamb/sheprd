//! Settings: what the broker keeps for every client, and the app's own.

use super::{
    alerts,
    shell::{AppView, Page, empty, title_strip},
    theme::Palette,
    widgets::{Weight, button, icon, section, segments},
};
use gpui::{
    AnyElement, ClickEvent, Context, Div, FontWeight, IntoElement, SharedString, div, prelude::*,
    px, relative,
};
use gpui_kit::component::switch::Switch;
use sheprd_machine_broker_client::protocol::{
    BrokerSettings, NewMachineDefaults, OnQuit, SettingsChange,
};
use sheprd_machine_host::{Display, Limits};
use sheprd_vm_menubar::{
    model::{MenuAction, format_bytes},
    prefs::Pref,
};
use std::sync::LazyLock;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Pane {
    General,
    Machines,
    Agents,
    Permissions,
    Storage,
}

const PANES: [(Pane, &str, &str); 5] = [
    (Pane::General, "icons/settings.svg", "General"),
    (Pane::Machines, "icons/computer.svg", "Machines"),
    (Pane::Agents, "icons/plug.svg", "Agents"),
    (Pane::Permissions, "icons/shield.svg", "Permissions"),
    (Pane::Storage, "icons/library.svg", "Storage"),
];

/// What this Mac can give a machine.
static LIMITS: LazyLock<Limits> = LazyLock::new(Limits::host);
const CPUS: [u16; 4] = [4, 6, 8, 12];
const MEMORY: [u16; 4] = [8, 12, 16, 32];
const LEASES: [(u64, &str); 3] = [(60, "1 minute"), (600, "10 minutes"), (3600, "1 hour")];
const AUTOMATIC: &str = "Automatic";

impl AppView {
    pub(crate) fn settings_window(
        &self,
        pane: Pane,
        colors: &Palette,
        cx: &mut Context<Self>,
    ) -> Div {
        let title = PANES
            .iter()
            .find(|(known, ..)| *known == pane)
            .map_or("", |(.., title)| *title);
        div()
            .flex()
            .size_full()
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_none()
                    .w(px(180.))
                    .h_full()
                    .bg(colors.side)
                    .border_r_1()
                    .border_color(colors.line)
                    .child(title_strip("settings-sidebar-title"))
                    .child(div().px(px(9.)).children(PANES.map(|(pane, path, title)| {
                        self.nav_row(title, Page::Settings(pane), colors, cx)
                            .child(icon(path, colors.sub))
                            .child(title)
                    }))),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .child(
                        title_strip("settings-title").px(px(22.)).child(
                            div()
                                .text_size(px(17.))
                                .font_weight(FontWeight::SEMIBOLD)
                                .child(title),
                        ),
                    )
                    .child(
                        div()
                            .id(title)
                            .flex_1()
                            .min_h_0()
                            .overflow_y_scroll()
                            .px(px(22.))
                            .pb(px(22.))
                            .child(match pane {
                                Pane::General => self.general(colors, cx),
                                Pane::Machines => self.new_machines(colors, cx),
                                Pane::Agents => self.connections(colors, cx),
                                Pane::Permissions => self.permissions(colors, cx),
                                Pane::Storage => self.storage(colors, cx),
                            }),
                    ),
            )
    }

    /// The broker's settings, or what to say instead of them.
    fn kept(&self, colors: &Palette, cx: &mut Context<Self>) -> Result<BrokerSettings, Div> {
        let snapshot = &self.data.snapshot;
        if !snapshot.connected {
            return Err(empty("Connecting to your machines…", colors));
        }
        match (&snapshot.settings, self.outdated_notice(colors, cx)) {
            (Some(settings), _) => Ok(settings.clone()),
            (None, notice) => Err(div().children(notice)),
        }
    }

    /// Why agents get stricter rules than the person chose.
    fn unread_notice(&self, colors: &Palette) -> Option<Div> {
        let problem = self.data.snapshot.settings_problem.as_ref()?;
        Some(
            notice(colors.need_wash)
                .child(div().font_weight(FontWeight::SEMIBOLD).child(
                    "Your settings could not be read, so agents may do as little as possible",
                ))
                .child(
                    div()
                        .text_size(px(12.))
                        .child(format!("Change any of them to save them again. {problem}")),
                ),
        )
    }

    /// Offers to restart a broker that is older than the app.
    pub(crate) fn outdated_notice(&self, colors: &Palette, cx: &mut Context<Self>) -> Option<Div> {
        if !self.data.snapshot.outdated_broker() {
            return None;
        }
        let service = self.data.snapshot.broker_service;
        let restarting = self.pending("broker/").is_some();
        Some(
            notice(colors.need_wash)
                .child(
                    div()
                        .font_weight(FontWeight::SEMIBOLD)
                        .child("An older version is still running your machines"),
                )
                .child(div().text_size(px(12.)).child(if service {
                    "Settings and history need the new one, which a restart brings."
                } else {
                    "Settings and history need a newer one. Update and reopen the app that runs them."
                }))
                .when(service, |notice| {
                    notice.child(
                        div().flex().pt(px(4.)).child(
                            button(
                                "restart-broker",
                                None,
                                if restarting { "Restarting…" } else { "Restart…" },
                                Weight::Plain,
                                !restarting,
                                colors,
                            )
                            .when(!restarting, |button| {
                                button.on_click(cx.listener(|view, _: &ClickEvent, window, cx| {
                                    view.ask_restart(window, cx);
                                }))
                            }),
                        ),
                    )
                }),
        )
    }

    fn general(&self, colors: &Palette, cx: &mut Context<Self>) -> AnyElement {
        let snapshot = &self.data.snapshot;
        let prefs = snapshot.prefs;
        let shortcut = if alerts::shortcut_refused(cx) {
            "Another app already uses these keys.".to_owned()
        } else {
            "Works in every app, and acts at once.".to_owned()
        };
        let on_quit = match &snapshot.settings {
            Some(settings) => setting(
                "When I quit",
                "What happens to machines that are running.",
                self.choices(
                    "on-quit",
                    &[
                        (OnQuit::LeaveRunning, "Leave running"),
                        (OnQuit::Suspend, "Suspend"),
                        (OnQuit::Ask, "Ask me"),
                    ],
                    settings.on_quit,
                    |value| change(SettingsChange::OnQuit { value }),
                    colors,
                    cx,
                ),
                colors,
            )
            .into_any_element(),
            None => div()
                .children(self.outdated_notice(colors, cx))
                .into_any_element(),
        };
        div()
            .children(snapshot.opens_at_login.map(|on| {
                self.switch_row(
                    "Open at login",
                    "In the menu bar, without a window.",
                    on,
                    MenuAction::OpenAtLogin,
                    colors,
                    cx,
                )
            }))
            .child(on_quit)
            .child(self.switch_row(
                "Notify me when an agent needs me",
                "",
                prefs.notify,
                |on| MenuAction::SetPref(Pref::Notify(on)),
                colors,
                cx,
            ))
            .child(self.switch_row(
                format!("Disconnect all agents with {}", alerts::KEYS_LABEL),
                shortcut,
                prefs.shortcut,
                |on| MenuAction::SetPref(Pref::Shortcut(on)),
                colors,
                cx,
            ))
            .into_any_element()
    }

    fn new_machines(&self, colors: &Palette, cx: &mut Context<Self>) -> AnyElement {
        let settings = match self.kept(colors, cx) {
            Ok(settings) => settings,
            Err(instead) => return instead.into_any_element(),
        };
        let now = settings.new_machines;
        let within = |all: &[u16], most: u16, unit: &str| -> Vec<(Option<u16>, SharedString)> {
            std::iter::once((None, AUTOMATIC.into()))
                .chain(
                    all.iter()
                        .filter(|value| **value <= most)
                        .map(|value| (Some(*value), format!("{value}{unit}").into())),
                )
                .collect()
        };
        let cpus = within(&CPUS, *LIMITS.cpus.end(), "");
        let memory = within(&MEMORY, *LIMITS.memory_gib.end(), " GB");
        let displays: Vec<(Option<String>, SharedString)> = [
            (None, AUTOMATIC.into()),
            (Some(Display::Fit.to_string()), "Fits the window".into()),
        ]
        .into_iter()
        .chain(Display::PRESETS[..2].iter().map(|size| {
            let size = size.to_string();
            let label = size.replace('x', " × ").into();
            (Some(size), label)
        }))
        .collect();
        let defaults = |edit: fn(&mut NewMachineDefaults, Option<u16>)| {
            let now = now.clone();
            move |value| {
                let mut defaults = now.clone();
                edit(&mut defaults, value);
                change(SettingsChange::NewMachines { defaults })
            }
        };
        let display = {
            let now = now.clone();
            move |display| {
                change(SettingsChange::NewMachines {
                    defaults: NewMachineDefaults {
                        display,
                        ..now.clone()
                    },
                })
            }
        };
        div()
            .children(self.unread_notice(colors))
            .child(
                section("Newly installed machines").pt(px(4.)).child(
                    note(
                        "Machines made from an image keep what the image has, and existing ones keep theirs.",
                        colors,
                    )
                    .font_weight(FontWeight::NORMAL),
                ),
            )
            .child(setting(
                "Processors",
                format!("This Mac has {}.", LIMITS.cpus.end()),
                self.choices(
                    "cpus",
                    &cpus,
                    now.cpus,
                    defaults(|defaults, value| defaults.cpus = value),
                    colors,
                    cx,
                ),
                colors,
            ))
            .child(setting(
                "Memory",
                format!("Up to {} GB on this Mac.", LIMITS.memory_gib.end()),
                self.choices(
                    "memory",
                    &memory,
                    now.memory_gib,
                    defaults(|defaults, value| defaults.memory_gib = value),
                    colors,
                    cx,
                ),
                colors,
            ))
            .child(
                div()
                    .py(px(11.))
                    .border_b_1()
                    .border_color(colors.line)
                    .child("Display")
                    .child(div().flex().pt(px(7.)).child(self.choices(
                        "display",
                        &displays,
                        now.display.clone(),
                        display,
                        colors,
                        cx,
                    ))),
            )
            .child(section("Sharing").pt(px(20.)))
            .child(self.switch_row(
                "Keep one slot for me",
                "Agents cannot start a machine that would leave you none.",
                settings.agents.keep_slot_for_person,
                |kept| change(SettingsChange::KeepSlot { kept }),
                colors,
                cx,
            ))
            .into_any_element()
    }

    fn connections(&self, colors: &Palette, cx: &mut Context<Self>) -> AnyElement {
        let snapshot = &self.data.snapshot;
        let connection = if snapshot.embedded_broker {
            let detail = match &snapshot.mcp_http_url {
                Some(url) if snapshot.prefs.connections => url.clone(),
                _ if snapshot.prefs.connections => "Opening…".to_owned(),
                _ => "Agents with a key cannot connect. Those set up for one app still can."
                    .to_owned(),
            };
            self.switch_row(
                "Accept connections from apps on this Mac",
                detail,
                snapshot.prefs.connections,
                |on| MenuAction::SetPref(Pref::Connections(on)),
                colors,
                cx,
            )
            .into_any_element()
        } else {
            note(
                "Another program runs your machines now, so it decides whether agents can connect.",
                colors,
            )
            .into_any_element()
        };
        div()
            .child(section("Connected").pt(px(4.)))
            .child(self.agents_list(colors, cx))
            .child(section("Connection").pt(px(22.)))
            .child(connection)
            .into_any_element()
    }

    fn permissions(&self, colors: &Palette, cx: &mut Context<Self>) -> AnyElement {
        let settings = match self.kept(colors, cx) {
            Ok(settings) => settings,
            Err(instead) => return instead.into_any_element(),
        };
        let rules = settings.agents;
        div()
            .children(self.unread_notice(colors))
            .child(note(
                "Agents only reach virtual machines here, never this Mac. These rules are for agents that connect to Sheprd VM. Agents you run in Sheprd follow Sheprd’s own.",
                colors,
            ))
            .child(section("Agents may").pt(px(16.)))
            .child(self.switch_row(
                "Make machines and images",
                "Copies of your images and machines, which use disk space.",
                rules.make_machines,
                |allowed| change(SettingsChange::MakeMachines { allowed }),
                colors,
                cx,
            ))
            .child(self.switch_row(
                "Start and stop my machines",
                "They always may with a temporary one they made.",
                rules.power,
                |allowed| change(SettingsChange::Power { allowed }),
                colors,
                cx,
            ))
            .child(self.switch_row(
                "Run commands and copy files",
                "Without it they still use the screen, mouse, and keyboard.",
                rules.run_commands,
                |allowed| change(SettingsChange::RunCommands { allowed }),
                colors,
                cx,
            ))
            .child(section("Limits").pt(px(20.)))
            .child(setting(
                "Longest turn without checking in",
                "After this, the machine is free for others.",
                self.choices(
                    "lease",
                    &LEASES,
                    rules.longest_lease_seconds,
                    |seconds| change(SettingsChange::LongestLease { seconds }),
                    colors,
                    cx,
                ),
                colors,
            ))
            .into_any_element()
    }

    fn storage(&self, colors: &Palette, cx: &mut Context<Self>) -> AnyElement {
        let snapshot = &self.data.snapshot;
        let machines: u64 = snapshot.machines.iter().map(|m| m.disk_bytes).sum();
        let images: u64 = snapshot.images.iter().map(|i| i.disk_bytes).sum();
        let total = machines + images;
        let share = |part: u64| relative(part as f32 / total.max(1) as f32);
        let legend = |color, text: String| {
            div()
                .flex()
                .items_center()
                .gap(px(6.))
                .child(div().size(px(8.)).rounded_full().bg(color))
                .child(text)
        };
        div()
            .child(setting(
                "Machines and images",
                "Copies share space until they change, so the real total can be smaller.",
                button(
                    "show-folder",
                    None,
                    "Show in Finder",
                    Weight::Plain,
                    true,
                    colors,
                )
                .on_click(cx.listener(|view, _: &ClickEvent, _, cx| {
                    match sheprd_machine_host::store::root() {
                        Ok(folder) => cx.reveal_path(&folder),
                        Err(error) => view.say(error.to_string(), true, cx),
                    }
                })),
                colors,
            ))
            .child(section(format!("{} used", format_bytes(total))).pt(px(18.)))
            .child(
                div()
                    .flex()
                    .gap(px(2.))
                    .my(px(9.))
                    .h(px(12.))
                    .rounded(px(4.))
                    .overflow_hidden()
                    .bg(colors.side)
                    .child(div().h_full().w(share(machines)).bg(colors.sub))
                    .child(div().h_full().w(share(images)).bg(colors.running)),
            )
            .child(
                div()
                    .flex()
                    .gap(px(18.))
                    .text_size(px(12.))
                    .text_color(colors.sub)
                    .child(legend(
                        colors.sub,
                        format!("Machines {}", format_bytes(machines)),
                    ))
                    .child(legend(
                        colors.running,
                        format!("Images {}", format_bytes(images)),
                    )),
            )
            .into_any_element()
    }

    fn switch_row(
        &self,
        title: impl Into<SharedString>,
        detail: impl Into<SharedString>,
        on: bool,
        action: impl Fn(bool) -> MenuAction + 'static,
        colors: &Palette,
        cx: &mut Context<Self>,
    ) -> Div {
        let title = title.into();
        let switch = Switch::new(title.clone())
            .checked(on)
            .accessibility_label(title.clone())
            .on_change(cx.listener(move |view, on: &bool, _, cx| view.act(action(*on), cx)));
        setting(title, detail, switch, colors)
    }

    fn choices<T, L>(
        &self,
        id: &'static str,
        choices: &[(T, L)],
        chosen: T,
        action: impl Fn(T) -> MenuAction + Clone + 'static,
        colors: &Palette,
        cx: &mut Context<Self>,
    ) -> Div
    where
        T: Clone + PartialEq + 'static,
        L: Clone + Into<SharedString>,
    {
        let view = cx.entity().downgrade();
        segments(id, choices, chosen, colors, move |value, _, cx| {
            let _ = view.update(cx, |view, cx| view.act(action(value), cx));
        })
    }
}

fn change(change: SettingsChange) -> MenuAction {
    MenuAction::ChangeSetting(change)
}

/// One setting: what it is, a line about it, and its control.
fn setting(
    title: impl Into<SharedString>,
    detail: impl Into<SharedString>,
    control: impl IntoElement,
    colors: &Palette,
) -> Div {
    let detail = detail.into();
    div()
        .flex()
        .items_center()
        .gap(px(16.))
        .py(px(11.))
        .border_b_1()
        .border_color(colors.line)
        .child(
            div()
                .flex_1()
                .min_w_0()
                .child(title.into())
                .when(!detail.is_empty(), |words| {
                    words.child(
                        div()
                            .text_size(px(12.))
                            .text_color(colors.sub)
                            .child(detail),
                    )
                }),
        )
        .child(div().flex_none().child(control))
}

fn note(text: impl Into<SharedString>, colors: &Palette) -> Div {
    div()
        .pt(px(3.))
        .text_size(px(12.))
        .text_color(colors.sub)
        .child(text.into())
}

fn notice(wash: gpui::Hsla) -> Div {
    div()
        .flex()
        .flex_col()
        .gap(px(3.))
        .mb(px(14.))
        .px(px(12.))
        .py(px(10.))
        .rounded(px(9.))
        .bg(wash)
}
