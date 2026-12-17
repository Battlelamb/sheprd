//! Linux and Windows presentation of the same menu tree installed in macOS's menu bar.
//! The shared popup state isolates terminal input; actions are dispatched only
//! after restoring the focus from before the menu opened.

#[cfg(all(feature = "integration-test", target_os = "linux"))]
pub(crate) mod native;
mod render;

use crate::{SheprdWindow, controls::Command, i18n::fl, menu::Page};
use gpui::*;
use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};

#[derive(Default)]
pub(crate) struct Geometry {
    pub(crate) content: Rc<Cell<Bounds<Pixels>>>,
    bar: Rc<Cell<Bounds<Pixels>>>,
    buttons: Rc<RefCell<Vec<Bounds<Pixels>>>>,
}

impl Geometry {
    pub(crate) fn compact(&self) -> bool {
        self.buttons.borrow().len() == 1
    }
}

struct Panel {
    selected: Option<usize>,
    scroll: ScrollHandle,
    bounds: Rc<Cell<Bounds<Pixels>>>,
}

impl Panel {
    fn new(menu: &OwnedMenu, enter: bool) -> Self {
        Self {
            selected: if enter {
                menu.items.iter().position(enabled)
            } else {
                None
            },
            scroll: ScrollHandle::new(),
            bounds: Rc::default(),
        }
    }
}

fn enabled(item: &OwnedMenuItem) -> bool {
    match item {
        OwnedMenuItem::Action { disabled, .. } => !disabled,
        OwnedMenuItem::Submenu(menu) => !menu.disabled,
        _ => false,
    }
}

fn submenu(menu: &OwnedMenu, index: usize) -> Option<&OwnedMenu> {
    match menu.items.get(index)? {
        OwnedMenuItem::Submenu(child) if !child.disabled => Some(child),
        _ => None,
    }
}

pub(crate) struct OpenMenu {
    root: OwnedMenu,
    /// None when the compact list of headings is itself the first panel.
    heading: Option<usize>,
    panels: Vec<Panel>,
    /// A hover opens a preview without moving the keyboard into it.
    active: usize,
    pointer: Option<Point<Pixels>>,
    pending: Option<Task<()>>,
    pub(crate) return_focus: Option<FocusHandle>,
}

impl OpenMenu {
    fn show(&mut self, heading: Option<usize>) {
        let menu = match heading {
            None => &self.root,
            Some(index) => {
                let Some(child) = submenu(&self.root, index) else {
                    return;
                };
                child
            }
        };
        self.heading = heading;
        self.panels = vec![Panel::new(menu, true)];
        self.active = 0;
        self.pending = None;
        self.pointer = None;
    }

    fn at(&self, depth: usize) -> Option<&OwnedMenu> {
        self.panels.get(depth)?;
        let mut menu = match self.heading {
            Some(index) => submenu(&self.root, index)?,
            None => &self.root,
        };
        for panel in self.panels.get(..depth)? {
            menu = submenu(menu, panel.selected?)?;
        }
        Some(menu)
    }

    fn select(&mut self, depth: usize, index: usize, enter: bool) {
        let Some(menu) = self.at(depth) else { return };
        let selected = menu.items.get(index).is_some_and(enabled).then_some(index);
        let child = submenu(menu, index).map(|child| Panel::new(child, enter));
        self.panels.truncate(depth + 1);
        self.panels[depth].selected = selected;
        self.active = depth;
        if let Some(child) = child {
            self.panels.push(child);
            if enter {
                self.active += 1;
            }
        }
    }

    fn back(&mut self, depth: usize) {
        self.panels.truncate(depth + 1);
        self.active = depth;
        self.pending = None;
    }

    fn step(&mut self, key: &str) {
        self.back(self.active);
        let Some(menu) = self.at(self.active) else {
            return;
        };
        let mut rows = (0..menu.items.len()).filter(|&i| enabled(&menu.items[i]));
        let next = match (key, self.panels[self.active].selected) {
            ("down", Some(index)) => rows.clone().find(|&i| i > index).or_else(|| rows.next()),
            ("up", Some(index)) => rows
                .clone()
                .rfind(|&i| i < index)
                .or_else(|| rows.next_back()),
            ("end" | "up", _) => rows.next_back(),
            _ => rows.next(),
        };
        let panel = &mut self.panels[self.active];
        panel.selected = next;
        if let Some(index) = next {
            panel.scroll.scroll_to_item(index);
        }
    }

    fn cycle(&mut self, backwards: bool) {
        let Some(heading) = self.heading else { return };
        let mut indexes = (0..self.root.items.len()).filter(|&i| enabled(&self.root.items[i]));
        let next = if backwards {
            indexes
                .clone()
                .rfind(|&i| i < heading)
                .or_else(|| indexes.next_back())
        } else {
            indexes
                .clone()
                .find(|&i| i > heading)
                .or_else(|| indexes.next())
        };
        if let Some(index) = next {
            self.show(Some(index));
        }
    }
}

// While crossing another row diagonally toward an open child, allow time to
// reach it. Straight up/down movement and presses always switch immediately.
pub(crate) fn towards_child(from: Point<Pixels>, to: Point<Pixels>, child: Bounds<Pixels>) -> bool {
    let edge = if from.x < child.left() {
        child.left()
    } else {
        child.right()
    };
    let dx = edge - from.x;
    let step = to.x - from.x;
    if step == px(0.) || step.signum() != dx.signum() || step.abs() > dx.abs() {
        return false;
    }
    let y = from.y + (to.y - from.y) * (dx / step);
    y >= child.top() - px(6.) && y <= child.bottom() + px(6.)
}

/// Action availability belongs to the previously focused element, not the
/// popup that is about to take focus. OS-only menu entries aren't selectable.
fn validate(menu: &mut OwnedMenu, view: &SheprdWindow, core: bool, window: &Window, cx: &mut App) {
    for item in &mut menu.items {
        match item {
            OwnedMenuItem::Action {
                action,
                disabled,
                checked,
                ..
            } => {
                // The window's dispatch tree misses app-wide handlers such as
                // Quit's, which only the app's own check counts.
                *disabled |= !window.is_action_available(action.as_ref(), cx)
                    && !cx.is_action_available(action.as_ref());
                if let Some(run) = action.as_any().downcast_ref::<crate::RunCommand>() {
                    match run.command {
                        Command::ToggleSidebar => *checked = view.sidebar_visible,
                        Command::ToggleMenuBar => *checked = view.menu_bar_visible,
                        Command::ToggleStatusBar => *checked = view.status_bar_visible,
                        Command::ToggleModPanel => *checked = !view.mods.panel_hidden(),
                        Command::ToggleZenMode => *checked = view.zen_layout(),
                        Command::ToggleFullScreen => *checked = window.is_fullscreen(),
                        Command::MirrorCorePane => *disabled |= !core,
                        Command::ClearPane => *disabled |= !core && !view.live.supports_pane_clear,
                        Command::EditScrollback => {
                            *disabled |= !core && !view.live.supports_edit_scrollback
                        }
                        _ => {}
                    }
                }
            }
            OwnedMenuItem::Submenu(menu) => validate(menu, view, core, window, cx),
            _ => {}
        }
    }
}

impl SheprdWindow {
    /// Whether the window draws a menu bar in its own layout. macOS keeps its
    /// menus in the system's bar, so its window never does.
    pub(crate) fn menu_bar_shown(&self) -> bool {
        super::IN_WINDOW && self.menu_bar_visible
    }

    /// Whether the main view itself draws the in-window menu bar, rather than
    /// a host's top-level `Region::MenuBar`.
    pub(crate) fn show_body_menu_bar(&self, zen: bool) -> bool {
        super::IN_WINDOW && !zen && !self.hosted_menu_bar
    }

    pub(crate) fn open_application_menu(
        &mut self,
        index: Option<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(menu) = &mut self.menu.application {
            menu.show(index);
            cx.notify();
            return;
        }
        let return_focus = window.focused(cx);
        let core = self.core_terminals.focused_view(window, cx).is_some();
        let menus = super::hosted_menus(cx).unwrap_or_else(|| {
            super::menus(&self.config)
                .into_iter()
                .map(Menu::owned)
                .collect()
        });
        let mut root = OwnedMenu {
            name: fl!("menus-menu").into(),
            items: menus.into_iter().map(OwnedMenuItem::Submenu).collect(),
            disabled: false,
        };
        if index.is_some_and(|i| submenu(&root, i).is_none()) {
            return;
        }
        validate(&mut root, self, core, window, cx);
        if !self.open_menu(window, cx) {
            return;
        }
        let mut menu = OpenMenu {
            root,
            heading: None,
            panels: Vec::new(),
            active: 0,
            pointer: None,
            pending: None,
            return_focus,
        };
        menu.show(index);
        self.menu.application = Some(menu);
        self.menu.page = Some(Page::Application);
        cx.notify();
    }

    /// Closes the open popup, which keeps its own copy of the menus, once a
    /// config change rebuilds the bar so it cannot offer items that left.
    pub(crate) fn close_stale_application_menu(&mut self, cx: &mut Context<Self>) {
        if self.menu.application.take().is_none() {
            return;
        }
        self.menu.page = None;
        cx.notify();
    }

    fn application_hover(
        &mut self,
        depth: usize,
        index: usize,
        position: Point<Pixels>,
        cx: &mut Context<Self>,
    ) {
        let Some(menu) = &mut self.menu.application else {
            return;
        };
        let Some(panel) = menu.panels.get(depth) else {
            return;
        };
        let previous = menu.pointer.replace(position);
        if previous == Some(position) {
            return;
        }
        menu.pending = None;
        if panel.selected == Some(index) && menu.panels.len() > depth + 1 {
            return;
        }
        if let Some(child) = menu.panels.get(depth + 1)
            && previous.is_some_and(|from| towards_child(from, position, child.bounds.get()))
        {
            menu.pending = Some(cx.spawn(async move |this, cx| {
                cx.background_executor()
                    .timer(std::time::Duration::from_millis(150))
                    .await;
                let _ = this.update(cx, |this, cx| {
                    if let Some(menu) = &mut this.menu.application {
                        menu.select(depth, index, false);
                        cx.notify();
                    }
                });
            }));
            return;
        }
        if menu.active == depth
            && panel.selected == Some(index)
            && !menu.at(depth).is_some_and(|m| submenu(m, index).is_some())
        {
            return;
        }
        menu.select(depth, index, false);
        cx.notify();
    }

    fn application_choose(
        &mut self,
        depth: usize,
        index: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(menu) = &mut self.menu.application else {
            return;
        };
        menu.pending = None;
        let Some(item) = menu
            .at(depth)
            .and_then(|m| m.items.get(index))
            .filter(|i| enabled(i))
        else {
            return;
        };
        match item {
            OwnedMenuItem::Action { action, .. } => {
                let action = action.boxed_clone();
                self.dismiss_menu(window, cx);
                // GPUI dispatches on the next frame, with the original focus restored.
                window.dispatch_action(action, cx);
            }
            OwnedMenuItem::Submenu(_) => {
                menu.select(depth, index, true);
                cx.notify();
            }
            _ => {}
        }
    }

    fn application_key(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        cx.stop_propagation();
        window.prevent_default();
        let Some(menu) = &mut self.menu.application else {
            return;
        };
        menu.pending = None;
        menu.pointer = Some(window.mouse_position());
        let depth = menu.active;
        let selected = menu.panels[depth].selected;
        match event.keystroke.key.as_str() {
            "left" | "escape" if menu.panels.len() > 1 => menu.back(menu.panels.len() - 2),
            "escape" | "f10" => return self.dismiss_menu(window, cx),
            key @ ("up" | "down" | "home" | "end") => menu.step(key),
            "enter" | "space" => {
                if let Some(index) = selected {
                    return self.application_choose(depth, index, window, cx);
                }
            }
            "left" => menu.cycle(true),
            "right" => {
                if let Some(index) = selected
                    && menu.at(depth).and_then(|m| submenu(m, index)).is_some()
                {
                    menu.select(depth, index, true);
                } else {
                    menu.cycle(false);
                }
            }
            _ => return,
        }
        cx.notify();
    }
}

#[cfg(test)]
mod tests;
