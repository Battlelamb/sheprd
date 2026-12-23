//! What opens over the page to ask one thing: a new machine, a name, or
//! whether the person is sure.

use super::{
    CloseSheet, SubmitSheet,
    shell::AppView,
    theme::{CARD_RADIUS, Palette},
    widgets::{Weight, button, icon, segments},
};
use gpui::{
    AnyElement, ClickEvent, Context, Div, Entity, FontWeight, IntoElement, MouseButton, Role,
    SharedString, Stateful, Subscription, Window, div, hsla, prelude::*, px,
};
use gpui_kit::component::{
    input::{Input, InputEvent, InputState},
    switch::Switch,
};
use sheprd_vm_menubar::{
    model::{MenuAction, format_bytes},
    names,
};

/// A text field that belongs to a sheet.
pub(crate) struct Field {
    input: Entity<InputState>,
    _events: Subscription,
}

/// What a new machine starts from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Source {
    Image(String),
    Ubuntu,
    Macos,
}

/// Which names a new one may not repeat.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Taken {
    Machines,
    Images,
}

/// The agents most people connect; any other is typed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Agent {
    ClaudeCode,
    Codex,
    Cursor,
    Other,
}

const AGENTS: [(Agent, &str); 4] = [
    (Agent::ClaudeCode, "Claude Code"),
    (Agent::Codex, "Codex"),
    (Agent::Cursor, "Cursor"),
    (Agent::Other, "Other"),
];

pub(crate) enum Sheet {
    New {
        source: Source,
        name: Field,
        keep: bool,
    },
    Name {
        title: String,
        body: &'static str,
        button: &'static str,
        name: Field,
        taken: Taken,
        /// The action the typed name makes.
        action: Box<dyn Fn(String) -> MenuAction>,
    },
    Connect {
        agent: Agent,
        name: Field,
    },
    Confirm {
        title: String,
        body: String,
        button: &'static str,
        action: MenuAction,
    },
    /// What to do with the machines that run before quitting.
    Quit {
        machines: Vec<String>,
    },
}

impl Sheet {
    fn field(&self) -> Option<&Field> {
        match self {
            Self::New { name, .. } | Self::Name { name, .. } => Some(name),
            Self::Connect { name, agent } => (*agent == Agent::Other).then_some(name),
            Self::Confirm { .. } | Self::Quit { .. } => None,
        }
    }
}

impl AppView {
    fn field_with(value: String, window: &mut Window, cx: &mut Context<Self>) -> Field {
        let input = cx.new(|cx| InputState::new(window, cx).default_value(value));
        let events = cx.subscribe_in(&input, window, |view, _, event, window, cx| match event {
            InputEvent::PressEnter { .. } => view.submit_sheet(window, cx),
            InputEvent::Change => cx.notify(),
            _ => {}
        });
        Field {
            input,
            _events: events,
        }
    }

    fn show_sheet(&mut self, sheet: Sheet, window: &mut Window, cx: &mut Context<Self>) {
        match sheet.field() {
            Some(field) => field.input.update(cx, |input, cx| {
                input.focus(window, cx);
                input.select_all(window, cx);
            }),
            None => window.focus(&self.sheet_focus, cx),
        }
        self.sheet = Some(sheet);
        cx.notify();
    }

    /// Asks for a new machine, from `image` when one is given.
    pub(crate) fn ask_new_machine(
        &mut self,
        image: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let first = self.data.snapshot.images.first();
        let source = image
            .or_else(|| first.map(|image| image.name.clone()))
            .map_or(Source::Ubuntu, Source::Image);
        let name = self.suggested(&source);
        let name = Self::field_with(name, window, cx);
        let sheet = Sheet::New {
            source,
            name,
            keep: true,
        };
        self.show_sheet(sheet, window, cx);
    }

    fn suggested(&self, source: &Source) -> String {
        let base = match source {
            Source::Image(image) => image,
            Source::Ubuntu => "ubuntu",
            Source::Macos => "mac",
        };
        names::free(base, &self.names(Taken::Machines))
    }

    fn names(&self, taken: Taken) -> Vec<&str> {
        let snapshot = &self.data.snapshot;
        match taken {
            Taken::Machines => snapshot.machines.iter().map(|m| m.name.as_str()).collect(),
            Taken::Images => snapshot.images.iter().map(|i| i.name.as_str()).collect(),
        }
    }

    fn ask_name(
        &mut self,
        (title, body, button): (String, &'static str, &'static str),
        (suggested, taken): (String, Taken),
        action: impl Fn(String) -> MenuAction + 'static,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let name = Self::field_with(suggested, window, cx);
        let sheet = Sheet::Name {
            title,
            body,
            button,
            name,
            taken,
            action: Box::new(action),
        };
        self.show_sheet(sheet, window, cx);
    }

    pub(crate) fn ask_rename_machine(
        &mut self,
        name: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.ask_name(
            (format!("Rename {name}"), "", "Rename"),
            (name.clone(), Taken::Machines),
            move |new_name| MenuAction::RenameVm {
                name: name.clone(),
                new_name,
            },
            window,
            cx,
        );
    }

    pub(crate) fn ask_duplicate(
        &mut self,
        name: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let suggested = names::free(&name, &self.names(Taken::Machines));
        self.ask_name(
            (
                format!("Duplicate {name}"),
                "The copy uses space only for what changes in it.",
                "Duplicate",
            ),
            (suggested, Taken::Machines),
            move |new_name| MenuAction::DuplicateVm {
                name: name.clone(),
                new_name,
            },
            window,
            cx,
        );
    }

    pub(crate) fn ask_save_image(
        &mut self,
        machine: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let suggested = names::free(&machine, &self.names(Taken::Images));
        self.ask_name(
            (format!("Save {machine} as an image"), "New machines can then start from it as it is now, with its apps, files, and sign-ins.", "Save image"),
            (suggested, Taken::Images),
            move |image| MenuAction::SaveImage {
                machine: machine.clone(),
                image,
            },
            window,
            cx,
        );
    }

    pub(crate) fn ask_rename_image(
        &mut self,
        image: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.ask_name(
            (format!("Rename the image {image}"), "", "Rename"),
            (image.clone(), Taken::Images),
            move |new_name| MenuAction::RenameImage {
                image: image.clone(),
                new_name,
            },
            window,
            cx,
        );
    }

    pub(crate) fn ask_connect(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let name = Self::field_with(String::new(), window, cx);
        let agent = Agent::ClaudeCode;
        self.show_sheet(Sheet::Connect { agent, name }, window, cx);
    }

    fn confirm(
        &mut self,
        title: String,
        body: String,
        button: &'static str,
        action: MenuAction,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let sheet = Sheet::Confirm {
            title,
            body,
            button,
            action,
        };
        self.show_sheet(sheet, window, cx);
    }

    pub(crate) fn ask_force_off(
        &mut self,
        name: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.confirm(
            format!("Force {name} off?"),
            "It stops at once, as if its power were cut. Anything not saved in it is lost, so use this only when it does not shut down."
                .to_owned(),
            "Force power off",
            MenuAction::StopVm { name, force: true },
            window,
            cx,
        );
    }

    pub(crate) fn ask_delete_machine(
        &mut self,
        name: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let size = self.machine(&name).map_or(0, |machine| machine.disk_bytes);
        self.confirm(
            format!("Delete {name}?"),
            format!(
                "Its disk and everything on it is deleted ({}). This cannot be undone.",
                format_bytes(size)
            ),
            "Delete machine",
            MenuAction::DeleteVm(name),
            window,
            cx,
        );
    }

    pub(crate) fn ask_delete_image(
        &mut self,
        image: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.confirm(
            format!("Delete the image {image}?"),
            "Machines made from it stay as they are. You cannot make new ones from it, and this cannot be undone."
                .to_owned(),
            "Delete image",
            MenuAction::DeleteImage(image),
            window,
            cx,
        );
    }

    pub(crate) fn ask_revoke(
        &mut self,
        id: String,
        name: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.confirm(
            format!("Take {name}’s access away?"),
            "It stops at once and loses the machine it is using. To let it back in, connect it again."
                .to_owned(),
            "Revoke access",
            MenuAction::RevokeKey(id),
            window,
            cx,
        );
    }

    pub(crate) fn ask_disconnect(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.confirm(
            "Disconnect all agents?".to_owned(),
            "Every agent stops at once and loses its access. Temporary machines they were using are deleted; your other machines keep running. You’ll connect each agent again when you’re ready."
                .to_owned(),
            "Disconnect all agents",
            MenuAction::EmergencyDisconnect,
            window,
            cx,
        );
    }

    pub(crate) fn ask_restart(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.confirm(
            "Restart what runs your machines?".to_owned(),
            "Your machines keep running. Every agent using one loses its turn and has to ask for it again."
                .to_owned(),
            "Restart",
            MenuAction::RestartBroker,
            window,
            cx,
        );
    }

    pub(crate) fn ask_quit(
        &mut self,
        machines: Vec<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.show_sheet(Sheet::Quit { machines }, window, cx);
    }

    pub(crate) fn close_sheet(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.sheet.take().is_some() {
            window.focus(&self.focus, cx);
            cx.notify();
        }
    }

    /// What the sheet would do now, or `None` while something is missing.
    fn sheet_action(&self, cx: &Context<Self>) -> Option<MenuAction> {
        let sheet = self.sheet.as_ref()?;
        let typed = sheet
            .field()
            .map(|field| field.input.read(cx).value().trim().to_owned())
            .unwrap_or_default();
        let named = |taken| {
            let fine = !typed.is_empty() && names::problem(&typed, self.names(taken)).is_none();
            fine.then(|| typed.clone())
        };
        match sheet {
            Sheet::New { source, keep, .. } => match source {
                Source::Image(image) => Some(MenuAction::CreateVm {
                    image: image.clone(),
                    name: named(Taken::Machines)?,
                    keep: *keep,
                }),
                Source::Ubuntu | Source::Macos if self.installing() => None,
                Source::Ubuntu | Source::Macos => Some(MenuAction::InstallMachine {
                    macos: *source == Source::Macos,
                    name: named(Taken::Machines)?,
                }),
            },
            Sheet::Name { taken, action, .. } => Some(action(named(*taken)?)),
            Sheet::Connect {
                agent: Agent::Other,
                ..
            } => (!typed.is_empty()).then_some(MenuAction::ConnectAgent(typed)),
            Sheet::Connect { agent, .. } => AGENTS
                .iter()
                .find(|(known, _)| known == agent)
                .map(|(_, name)| MenuAction::ConnectAgent((*name).to_owned())),
            Sheet::Confirm { action, .. } => Some(action.clone()),
            Sheet::Quit { .. } => Some(MenuAction::QuitWith { suspend: true }),
        }
    }

    pub(crate) fn submit_sheet(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(action) = self.sheet_action(cx) {
            self.close_sheet(window, cx);
            self.act(action, cx);
        }
    }

    pub(crate) fn sheet_view(
        &self,
        colors: &Palette,
        cx: &mut Context<Self>,
    ) -> Option<impl IntoElement> {
        let sheet = self.sheet.as_ref()?;
        let ready = self.sheet_action(cx).is_some();
        let (title, label, weight, wide) = match sheet {
            Sheet::New { .. } => ("New machine".to_owned(), "Create", Weight::Primary, true),
            Sheet::Name { title, button, .. } => (title.clone(), *button, Weight::Primary, false),
            Sheet::Connect { .. } => (
                "Connect an agent".to_owned(),
                "Copy setup",
                Weight::Primary,
                false,
            ),
            Sheet::Confirm { title, button, .. } => (title.clone(), *button, Weight::Danger, false),
            Sheet::Quit { .. } => (
                "Quit Sheprd VM?".to_owned(),
                "Suspend and quit",
                Weight::Primary,
                false,
            ),
        };
        let content = match sheet {
            Sheet::New { source, keep, name } => {
                self.new_machine_form(source, *keep, name, colors, cx)
            }
            Sheet::Name {
                body, name, taken, ..
            } => vec![
                words(*body, colors).into_any_element(),
                self.name_field("Name", name, Some(*taken), colors, cx),
            ],
            Sheet::Connect { agent, name } => self.connect_form(*agent, name, colors, cx),
            Sheet::Confirm { body, .. } => vec![words(body.clone(), colors).into_any_element()],
            Sheet::Quit { machines } => {
                vec![words(names::running(machines), colors).into_any_element()]
            }
        };
        let sheet = div()
            .id("sheet")
            .role(Role::Dialog)
            .aria_label(title.clone())
            .occlude()
            .flex()
            .flex_col()
            .gap(px(14.))
            .w(px(if wide { 480. } else { 430. }))
            .max_w(gpui::relative(0.92))
            .max_h(gpui::relative(0.92))
            .overflow_y_scroll()
            .p(px(20.))
            .rounded(px(12.))
            .bg(colors.window)
            .border_1()
            .border_color(colors.line)
            .shadow_xl()
            // Presses here must not reach the veil, which closes the sheet.
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(
                div()
                    .text_size(px(16.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(title),
            )
            .children(content)
            .child(
                div()
                    .flex()
                    .gap(px(8.))
                    .justify_end()
                    .child(
                        button("sheet-cancel", None, "Cancel", Weight::Plain, true, colors)
                            .on_click(cx.listener(|view, _: &ClickEvent, window, cx| {
                                view.close_sheet(window, cx);
                            })),
                    )
                    .when(matches!(sheet, Sheet::Quit { .. }), |buttons| {
                        buttons.child(
                            button(
                                "sheet-leave",
                                None,
                                "Leave running",
                                Weight::Plain,
                                true,
                                colors,
                            )
                            .on_click(cx.listener(
                                |view, _: &ClickEvent, window, cx| {
                                    view.close_sheet(window, cx);
                                    view.act(MenuAction::QuitWith { suspend: false }, cx);
                                },
                            )),
                        )
                    })
                    .child(button("sheet-go", None, label, weight, ready, colors).when(
                        ready,
                        |button| {
                            button.on_click(cx.listener(|view, _: &ClickEvent, window, cx| {
                                view.submit_sheet(window, cx);
                            }))
                        },
                    )),
            );
        Some(
            div()
                .id("veil")
                .key_context("Sheet")
                .track_focus(&self.sheet_focus)
                .on_action(cx.listener(|view, _: &CloseSheet, window, cx| {
                    view.close_sheet(window, cx);
                }))
                .on_action(cx.listener(|view, _: &SubmitSheet, window, cx| {
                    view.submit_sheet(window, cx);
                }))
                .absolute()
                .inset_0()
                .occlude()
                .flex()
                .items_center()
                .justify_center()
                .bg(hsla(0., 0., 0., 0.38))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|view, _, window, cx| view.close_sheet(window, cx)),
                )
                .child(sheet),
        )
    }

    fn new_machine_form(
        &self,
        source: &Source,
        keep: bool,
        name: &Field,
        colors: &Palette,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let snapshot = &self.data.snapshot;
        let mut choices: Vec<(Source, &'static str, String, String)> = snapshot
            .images
            .iter()
            .map(|image| {
                (
                    Source::Image(image.name.clone()),
                    "icons/library.svg",
                    image.name.clone(),
                    format!(
                        "{} image · ready in seconds",
                        sheprd_vm_menubar::overview::system_name(image.guest_os)
                    ),
                )
            })
            .collect();
        for (choice, title, detail) in [
            (
                Source::Ubuntu,
                "Install Ubuntu",
                "Downloads it first · several minutes",
            ),
            (
                Source::Macos,
                "Install macOS",
                "Downloads about 26 GB from Apple · 30 minutes or more",
            ),
        ] {
            let detail = if self.installing() {
                "Another install is under way"
            } else {
                detail
            };
            choices.push((
                choice,
                "icons/download.svg",
                title.to_owned(),
                detail.to_owned(),
            ));
        }
        let mut form = vec![
            div()
                .flex()
                .flex_col()
                .gap(px(8.))
                .children(choices.into_iter().enumerate().map(
                    |(index, (choice, path, title, detail))| {
                        let on = choice == *source;
                        self.choice(index, on, path, title, detail, colors)
                            .on_click(cx.listener(move |view, _: &ClickEvent, window, cx| {
                                view.choose_source(choice.clone(), window, cx);
                            }))
                    },
                ))
                .into_any_element(),
        ];
        form.push(self.name_field("Name", name, Some(Taken::Machines), colors, cx));
        if matches!(source, Source::Image(_)) {
            form.push(
                div()
                    .flex()
                    .items_center()
                    .gap(px(12.))
                    .child(
                        div().flex_1().child("Keep it afterwards").child(
                            div()
                                .text_size(px(12.))
                                .text_color(colors.sub)
                                .child("Off deletes it when you stop using it."),
                        ),
                    )
                    .child(
                        Switch::new("keep")
                            .checked(keep)
                            .accessibility_label("Keep it afterwards")
                            .on_change(cx.listener(|view, on: &bool, _, cx| {
                                if let Some(Sheet::New { keep, .. }) = &mut view.sheet {
                                    *keep = *on;
                                    cx.notify();
                                }
                            })),
                    )
                    .into_any_element(),
            );
        }
        if *source == Source::Macos {
            form.push(
                words(
                    "Set it up on its screen here, then open Sheprd Agent on its desktop and install it, so agents can use it.",
                    colors,
                )
                .into_any_element(),
            );
        }
        let full = snapshot
            .capacity
            .as_ref()
            .is_some_and(|capacity| capacity.available == 0);
        if full {
            form.push(
                words(
                    if *source == Source::Macos {
                        "Every slot is in use. Installing macOS needs a free one after the download."
                    } else {
                        "Every slot is in use, so it will be created but not started."
                    },
                    colors,
                )
                .into_any_element(),
            );
        }
        form
    }

    pub(crate) fn choose_source(
        &mut self,
        choice: Source,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let suggestion = self.suggested(&choice);
        let Some(Sheet::New { source, .. }) = &self.sheet else {
            return;
        };
        let before = self.suggested(source);
        if let Some(Sheet::New { source, name, .. }) = &mut self.sheet {
            *source = choice;
            name.input.update(cx, |input, cx| {
                // A name the person typed stays.
                if input.value() == before {
                    input.set_value(suggestion, window, cx);
                }
            });
        }
        cx.notify();
    }

    fn connect_form(
        &self,
        agent: Agent,
        name: &Field,
        colors: &Palette,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let view = cx.entity().downgrade();
        let mut form = vec![
            words(
                "This makes a key for one agent and copies its setup. Paste that into the agent’s MCP settings. The key is shown only this once.",
                colors,
            )
            .into_any_element(),
            div()
                .flex()
                .child(segments(
                    "agent",
                    &AGENTS,
                    agent,
                    colors,
                    move |choice, window, cx| {
                        let _ = view.update(cx, |view, cx| view.choose_agent(choice, window, cx));
                    },
                ))
                .into_any_element(),
        ];
        if agent == Agent::Other {
            form.push(self.name_field("Agent", name, None, colors, cx));
        }
        form
    }

    fn choose_agent(&mut self, choice: Agent, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(Sheet::Connect { agent, name }) = &mut self.sheet {
            *agent = choice;
            if choice == Agent::Other {
                name.input.update(cx, |input, cx| input.focus(window, cx));
            }
            cx.notify();
        }
    }

    fn name_field(
        &self,
        label: &'static str,
        field: &Field,
        taken: Option<Taken>,
        colors: &Palette,
        cx: &Context<Self>,
    ) -> AnyElement {
        let value = field.input.read(cx).value();
        let problem = taken.and_then(|taken| names::problem(value.trim(), self.names(taken)));
        div()
            .flex()
            .flex_col()
            .gap(px(5.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(12.))
                    .child(div().flex_none().w(px(60.)).child(label))
                    .child(
                        div()
                            .flex_1()
                            .child(Input::new(&field.input).aria_label(label)),
                    ),
            )
            .children(problem.map(|problem| {
                div()
                    .pl(px(72.))
                    .text_size(px(12.))
                    .text_color(colors.danger)
                    .child(problem)
            }))
            .into_any_element()
    }

    fn choice(
        &self,
        index: usize,
        on: bool,
        path: &'static str,
        title: String,
        detail: String,
        colors: &Palette,
    ) -> Stateful<Div> {
        let (hover, ring) = (colors.hover, colors.agent);
        div()
            .id(("choice", index))
            .role(Role::RadioButton)
            .aria_label(SharedString::from(title.clone()))
            .aria_selected(on)
            .tab_index(0)
            .flex()
            .items_center()
            .gap(px(11.))
            .px(px(12.))
            .py(px(8.))
            .rounded(CARD_RADIUS)
            .border_1()
            .border_color(if on { colors.agent } else { colors.line })
            .focus_visible(move |style| style.border_color(ring))
            .bg(if on { colors.agent_wash } else { colors.card })
            .when(!on, |choice| choice.hover(move |style| style.bg(hover)))
            .cursor_pointer()
            .child(icon(path, if on { colors.agent } else { colors.sub }))
            .child(
                div()
                    .min_w_0()
                    .child(
                        div()
                            .truncate()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(title),
                    )
                    .child(
                        div()
                            .truncate()
                            .text_size(px(12.))
                            .text_color(colors.sub)
                            .child(detail),
                    ),
            )
    }

    /// Whether the broker is making a machine now.
    pub(crate) fn installing(&self) -> bool {
        self.data
            .snapshot
            .install
            .as_ref()
            .is_some_and(|install| install.running())
    }
}

fn words(text: impl Into<SharedString>, colors: &Palette) -> Div {
    div().text_color(colors.sub).child(text.into())
}
