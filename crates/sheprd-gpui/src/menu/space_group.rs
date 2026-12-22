//! Grouping the Spaces list from the sidebar: Move to group from a
//! workspace's menu, and a group heading's own menu to rename, mark, color,
//! reorder or ungroup it. Groups live in `sidebar::hosted::project_groups`,
//! the store Moonframe's Groups view shares, and hold this computer's
//! checkouts only.
// i18n: migrated

use super::Page;
use crate::{
    SheprdWindow,
    config::corners,
    i18n::fl,
    search_input::SearchInput,
    sidebar::hosted::project_groups::{GroupIcon, Groups, HUES, hue_for},
};
use gpui::{prelude::*, *};
use uuid::Uuid;

pub(crate) enum SpaceGroupMenu {
    /// Choosing the group `workspace` lists under.
    Picker {
        workspace: Box<sheprd_session::Workspace>,
        selected: Option<usize>,
        input: Entity<SearchInput>,
    },
    /// A group heading's menu; the field renames it.
    Heading {
        id: Uuid,
        input: Entity<SearchInput>,
    },
}

/// A row of the picker: a group, or out of every group.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Choice {
    Group(Uuid),
    Remove,
}

impl SheprdWindow {
    fn space_group_input(
        &self,
        placeholder: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<SearchInput> {
        let input = cx.new(SearchInput::new);
        input.update(cx, |input, cx| {
            input.set_placeholder_with(move || placeholder.clone(), cx);
            input.set_appearance(self.config.ui.clone(), self.theme.clone(), cx);
            window.focus(&input.focus, cx);
        });
        input
    }

    /// The menu's workspace, when it is a local checkout a group can hold.
    pub(super) fn groupable_menu_workspace(&self, cx: &App) -> Option<sheprd_session::Workspace> {
        let endpoint = self.endpoints.get(self.selected_endpoint)?;
        let groups = crate::sidebar::hosted::groups_for(endpoint, cx)?;
        let target = self.menu.target.as_ref()?;
        let sessions = self.sidebar_sessions(self.selected_endpoint, cx);
        let workspace = sessions
            .merged()
            .workspaces
            .iter()
            .find(|w| w.id == target.id)?
            .clone();
        groups.placeable(&workspace).then_some(workspace)
    }

    /// Opens Move to group over the workspace menu's workspace.
    pub(super) fn open_space_group_picker(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(workspace) = self.groupable_menu_workspace(cx) else {
            self.dismiss_menu(window, cx);
            return;
        };
        let input = self.space_group_input(fl!("space-group-new"), window, cx);
        self.menu.page = Some(Page::SpaceGroups);
        self.menu.error = None;
        self.menu.space_group = Some(SpaceGroupMenu::Picker {
            workspace: Box::new(workspace),
            selected: None,
            input,
        });
        cx.notify();
    }

    /// Opens group `id`'s menu at `anchor`, from its sidebar heading.
    pub(crate) fn open_space_group_menu(
        &mut self,
        id: Uuid,
        anchor: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(name) = cx
            .try_global::<Groups>()
            .and_then(|groups| groups.get(id))
            .map(|g| g.name.clone())
        else {
            return;
        };
        if !self.open_menu(window, cx) {
            return;
        }
        let input = self.space_group_input(fl!("space-group-rename"), window, cx);
        input.update(cx, |input, cx| {
            input.set_text_at(&name, name.len(), cx);
            input.select_all(cx);
        });
        self.menu.anchor = anchor;
        self.menu.page = Some(Page::SpaceGroupMenu);
        self.menu.space_group = Some(SpaceGroupMenu::Heading { id, input });
        cx.notify();
    }

    fn space_group_choices(&self, cx: &App) -> Vec<Choice> {
        let (Some(groups), Some(SpaceGroupMenu::Picker { workspace, .. })) =
            (cx.try_global::<Groups>(), &self.menu.space_group)
        else {
            return Vec::new();
        };
        let mut choices: Vec<Choice> = groups
            .entries()
            .iter()
            .map(|group| Choice::Group(group.id))
            .collect();
        // Only a placement of its own can be undone here: a worktree that
        // follows its project leaves with the project.
        if groups.member(workspace).is_some_and(|(_, own)| {
            own || workspace.worktree.as_ref().is_some_and(|tree| !tree.linked)
        }) {
            choices.push(Choice::Remove);
        }
        choices
    }

    fn choose_space_group(&mut self, choice: Choice, window: &mut Window, cx: &mut Context<Self>) {
        let Some(SpaceGroupMenu::Picker { workspace, .. }) = &self.menu.space_group else {
            return;
        };
        let workspace = workspace.clone();
        if cx.try_global::<Groups>().is_none() {
            return;
        }
        let group = match choice {
            Choice::Group(id) => Some(id),
            Choice::Remove => None,
        };
        cx.global_mut::<Groups>().place(&workspace, group);
        self.dismiss_menu(window, cx);
    }

    /// The typed name: an existing group's whatever its case, or a new one.
    fn submit_space_group_name(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(SpaceGroupMenu::Picker { input, .. }) = &self.menu.space_group else {
            return;
        };
        let name = input.read(cx).text().trim().to_owned();
        if name.is_empty() || cx.try_global::<Groups>().is_none() {
            return;
        }
        let groups = cx.global_mut::<Groups>();
        let found = match groups.named(&name) {
            Some(id) => Ok(id),
            None => groups.create_with(&name, None, Some(hue_for(&name))),
        };
        match found {
            Ok(id) => self.choose_space_group(Choice::Group(id), window, cx),
            Err(error) => {
                self.menu.error = Some(error.to_string());
                cx.notify();
            }
        }
    }

    fn rename_space_group(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(SpaceGroupMenu::Heading { id, input }) = &self.menu.space_group else {
            return;
        };
        let (id, name) = (*id, input.read(cx).text().to_owned());
        if cx.try_global::<Groups>().is_none() {
            return;
        }
        match cx.global_mut::<Groups>().rename(id, &name) {
            Ok(_) => self.dismiss_menu(window, cx),
            Err(error) => {
                self.menu.error = Some(error.to_string());
                cx.notify();
            }
        }
    }

    /// Runs `change` on the store and redraws, for the heading menu's
    /// buttons, which leave the menu open.
    fn change_space_groups(&mut self, cx: &mut Context<Self>, change: impl FnOnce(&mut Groups)) {
        if cx.try_global::<Groups>().is_some() {
            change(cx.global_mut::<Groups>());
            cx.notify();
        }
    }

    pub(in crate::menu) fn space_group_key(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let count = self.space_group_choices(cx).len();
        let input = match &self.menu.space_group {
            Some(SpaceGroupMenu::Picker { input, .. } | SpaceGroupMenu::Heading { input, .. }) => {
                input.clone()
            }
            None => return,
        };
        // Unhandled text must reach the native input system, including IME.
        if input.read(cx).is_composing() {
            return;
        }
        let key = event.keystroke.key.as_str();
        if !matches!(key, "escape" | "up" | "down" | "enter") {
            return;
        }
        cx.stop_propagation();
        window.prevent_default();
        match (key, &mut self.menu.space_group) {
            ("escape", _) => self.dismiss_menu(window, cx),
            ("enter", Some(SpaceGroupMenu::Heading { .. })) => self.rename_space_group(window, cx),
            ("enter", Some(SpaceGroupMenu::Picker { selected, .. })) => {
                let typed = !input.read(cx).text().trim().is_empty();
                match (*selected, typed) {
                    (_, true) => self.submit_space_group_name(window, cx),
                    (Some(index), false) => {
                        if let Some(&choice) = self.space_group_choices(cx).get(index) {
                            self.choose_space_group(choice, window, cx);
                        }
                    }
                    (None, false) => {}
                }
            }
            (key, Some(SpaceGroupMenu::Picker { selected, .. })) if count > 0 => {
                *selected = Some(match (*selected, key) {
                    (None, "up") => count - 1,
                    (None, _) => 0,
                    (Some(index), "up") => (index + count - 1) % count,
                    (Some(index), _) => (index + 1) % count,
                });
                cx.notify();
            }
            _ => {}
        }
    }

    pub(super) fn render_space_group(&self, cx: &mut Context<Self>) -> Div {
        let body = div()
            .flex()
            .flex_col()
            .gap(px(6.))
            .p(px(8.))
            .min_w(px(220.));
        let error = self.menu.error.clone().map(|error| {
            div()
                .text_xs()
                .text_color(rgb(self.theme.ink(self.theme.palette[1])))
                .child(error)
        });
        match &self.menu.space_group {
            Some(SpaceGroupMenu::Picker {
                workspace,
                selected,
                input,
            }) => body
                .debug_selector(|| "space-group-picker".into())
                .child(
                    div()
                        .font_weight(FontWeight::SEMIBOLD)
                        .truncate()
                        .child(fl!(
                            "space-group-move-title",
                            workspace = workspace.label.as_str()
                        )),
                )
                .child(self.space_group_rows(workspace, *selected, cx))
                .child(input.clone())
                .children(error),
            Some(SpaceGroupMenu::Heading { id, input }) => body
                .debug_selector(|| "space-group-menu".into())
                .child(input.clone())
                .children(error)
                .child(self.space_group_looks(*id, cx))
                .child(self.space_group_actions(*id, cx)),
            None => body,
        }
    }

    fn space_group_mark(&self, icon: Option<GroupIcon>, hue: Option<u8>, size: f32) -> AnyElement {
        let theme = &self.theme;
        let color = hue.map_or(theme.muted, |hue| {
            theme.ink(theme.palette[usize::from(hue)])
        });
        match icon {
            Some(icon) => svg()
                .flex_none()
                .size(px(size))
                .path(icon.path())
                .text_color(rgb(color))
                .into_any_element(),
            None => div()
                .flex_none()
                .size(px(size * 0.7))
                .rounded(px(2.))
                .bg(rgb(color))
                .into_any_element(),
        }
    }

    fn space_group_rows(
        &self,
        workspace: &sheprd_session::Workspace,
        selected: Option<usize>,
        cx: &mut Context<Self>,
    ) -> Div {
        let theme = &self.theme;
        let font = &self.config.ui;
        let Some(groups) = cx.try_global::<Groups>() else {
            return div();
        };
        let current = groups.member(workspace).map(|(id, _)| id);
        let mut list = div().flex().flex_col();
        for (index, choice) in self.space_group_choices(cx).into_iter().enumerate() {
            let (mark, label, ticked) = match choice {
                Choice::Group(id) => {
                    let Some(group) = groups.get(id) else {
                        continue;
                    };
                    (
                        Some(self.space_group_mark(group.icon, group.hue, font.size)),
                        group.name.clone(),
                        current == Some(id),
                    )
                }
                Choice::Remove => (None, fl!("space-group-remove"), false),
            };
            list = list.child(
                div()
                    .id(("space-group-row", index))
                    .debug_selector(move || format!("space-group-row-{index}"))
                    .min_h(px(font.line_height() + 10.))
                    .px(px(8.))
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .rounded(px(corners::SMALL))
                    .cursor_pointer()
                    .when(selected == Some(index), |row| row.bg(rgb(theme.active)))
                    .hover(|row| row.bg(rgb(theme.active)))
                    .child(
                        div()
                            .flex_none()
                            .w(px(font.size))
                            .flex()
                            .justify_center()
                            .children(mark),
                    )
                    .child(div().flex_1().min_w_0().truncate().child(label))
                    .when(ticked, |row| {
                        row.child(
                            svg()
                                .flex_none()
                                .size(px(font.size - 1.))
                                .path("icons/check.svg")
                                .text_color(rgb(theme.primary())),
                        )
                    })
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.choose_space_group(choice, window, cx)
                    })),
            );
        }
        list
    }

    /// The heading menu's mark and color choices, applied at once.
    fn space_group_looks(&self, id: Uuid, cx: &mut Context<Self>) -> Div {
        let theme = &self.theme;
        let size = self.config.ui.size;
        let Some(group) = cx.try_global::<Groups>().and_then(|groups| groups.get(id)) else {
            return div();
        };
        let (icon, hue) = (group.icon, group.hue);
        let cell = |name: String, on: bool| {
            div()
                .id(SharedString::from(name.clone()))
                .debug_selector(move || name.clone())
                .flex_none()
                .size(px(size + 10.))
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(corners::SMALL))
                .cursor_pointer()
                .when(on, |cell| cell.bg(rgb(theme.active)))
                .hover(|cell| cell.bg(rgb(theme.active)))
        };
        let mut icons = div().flex().flex_wrap().gap(px(2.));
        for choice in std::iter::once(None).chain(GroupIcon::ALL.into_iter().map(Some)) {
            let name = format!(
                "space-group-icon-{}",
                choice.map_or("none", GroupIcon::path)
            );
            icons = icons.child(
                cell(name, choice == icon)
                    .child(self.space_group_mark(choice, hue, size))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.change_space_groups(cx, |groups| groups.set_look(id, choice, hue))
                    })),
            );
        }
        let mut colors = div().flex().flex_wrap().gap(px(2.));
        for choice in std::iter::once(None).chain(HUES.map(Some)) {
            let fill = choice.map_or(theme.muted, |hue| {
                theme.ink(theme.palette[usize::from(hue)])
            });
            let name = format!("space-group-hue-{}", choice.unwrap_or(0));
            colors = colors.child(
                cell(name, choice == hue)
                    .child(div().size(px(size * 0.8)).rounded_full().bg(rgb(fill)))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.change_space_groups(cx, |groups| groups.set_look(id, icon, choice))
                    })),
            );
        }
        div()
            .flex()
            .flex_col()
            .gap(px(4.))
            .child(icons)
            .child(colors)
    }

    fn space_group_actions(&self, id: Uuid, cx: &mut Context<Self>) -> Div {
        let theme = &self.theme;
        let font = &self.config.ui;
        let row = |name: &'static str, icon: &'static str, label: String| {
            div()
                .id(name)
                .debug_selector(move || name.to_owned())
                .min_h(px(font.line_height() + 10.))
                .px(px(8.))
                .flex()
                .items_center()
                .gap(px(8.))
                .rounded(px(corners::SMALL))
                .cursor_pointer()
                .hover(|row| row.bg(rgb(theme.active)))
                .child(
                    svg()
                        .flex_none()
                        .size(px(font.size - 1.))
                        .path(icon)
                        .text_color(rgb(theme.subtext())),
                )
                .child(label)
        };
        div()
            .flex()
            .flex_col()
            .border_t_1()
            .border_color(rgb(theme.active))
            .pt(px(4.))
            .child(
                row(
                    "space-group-up",
                    "icons/arrow-up.svg",
                    fl!("space-group-move-up"),
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.change_space_groups(cx, |groups| {
                        groups.shift(id, true);
                    })
                })),
            )
            .child(
                row(
                    "space-group-down",
                    "icons/chevron-down.svg",
                    fl!("space-group-move-down"),
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.change_space_groups(cx, |groups| {
                        groups.shift(id, false);
                    })
                })),
            )
            .child(
                row(
                    "space-group-ungroup",
                    "icons/close.svg",
                    fl!("space-group-ungroup"),
                )
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.change_space_groups(cx, |groups| {
                        groups.remove(id);
                    });
                    this.dismiss_menu(window, cx);
                })),
            )
    }
}

#[cfg(test)]
mod tests;
