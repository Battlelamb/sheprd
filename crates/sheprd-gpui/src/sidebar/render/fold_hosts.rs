//! The heading's buttons: collapsing every host at once (or expanding them
//! all when they all are, as the phone's Workspaces tab offers), and pausing
//! every saved remote host while leaving Local connected (or resuming them all
//! when every one of them is already paused).

use crate::{
    SheprdWindow,
    config::corners,
    direction::Logical,
    i18n::fl,
    sidebar::{layout::SidebarLook, line_height, scaled},
};
use gpui::{prelude::*, *};

impl SheprdWindow {
    fn merged_sweep_button(
        &self,
        size: f32,
        icon: f32,
        cx: &mut Context<Self>,
    ) -> Option<Stateful<Div>> {
        if !self.config.layout.mode.lists_workspaces() || self.merged_worktrees(cx).is_empty() {
            return None;
        }
        let theme = &self.theme;
        let (foreground, surface) = (theme.foreground, theme.surface);
        let button = div()
            .id("sidebar-merged-sweep")
            .debug_selector(|| "sidebar-merged-sweep".into());
        Some(
            self.sidebar_button(button, fl!("merged-sweep-button"))
                .tooltip(move |_, cx| {
                    cx.new(|_| crate::menu::SettingsHint {
                        text: fl!("merged-sweep-button").into(),
                        foreground,
                        surface,
                    })
                    .into()
                })
                .flex_none()
                .size(px(size))
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(corners::SMALL))
                .cursor_pointer()
                .hover(|style| style.bg(rgb(theme.active)))
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_click(cx.listener(|this, _, window, cx| {
                    cx.stop_propagation();
                    this.open_merged_sweep(window, cx);
                }))
                .child(
                    svg()
                        .path("icons/sparkles.svg")
                        .size(px(icon))
                        .text_color(rgb(theme.muted)),
                ),
        )
    }

    /// App-menu button shown in the heading whenever the device footer (which
    /// otherwise hosts `sidebar-menu`) is hidden.
    fn header_menu_button(
        &self,
        size: f32,
        icon: f32,
        cx: &mut Context<Self>,
    ) -> Option<Stateful<Div>> {
        if self.device_footer_shown() {
            return None;
        }
        let theme = &self.theme;
        let (foreground, surface) = (theme.foreground, theme.surface);
        let label: SharedString = fl!("sidebar-menu-label").into();
        let hint = label.clone();
        let button = div()
            .id("sidebar-menu")
            .debug_selector(|| "sidebar-menu".into());
        Some(
            self.sidebar_button(button, label)
                .tooltip(move |_, cx| {
                    cx.new(|_| crate::usage::Hint {
                        text: hint.clone(),
                        foreground,
                        surface,
                    })
                    .into()
                })
                .flex_none()
                .size(px(size))
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(corners::SMALL))
                .cursor_pointer()
                .hover(|style| style.bg(rgb(theme.active)))
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_click(cx.listener(|this, event: &ClickEvent, window, cx| {
                    cx.stop_propagation();
                    this.menu.anchor = event.position();
                    this.open_menu(window, cx);
                }))
                .child(
                    svg()
                        .path("icons/more.svg")
                        .size(px(icon))
                        .text_color(rgb(theme.muted)),
                ),
        )
    }

    /// Keep the actions together wherever the current layout places them.
    pub(in crate::sidebar) fn sidebar_heading_buttons(
        &self,
        look: SidebarLook,
        cx: &mut Context<Self>,
    ) -> Option<Div> {
        let fold = self.fold_hosts_button(look, cx);
        let pause = self.pause_remote_button(look, cx);
        let font = &self.config.sidebar;
        let height = line_height(font) + 2. * look.density.header_padding();
        let size = scaled(font, 20.).min(height - 2.);
        let icon = scaled(font, 12.);
        let sweep = self.merged_sweep_button(size, icon, cx);
        let merge = self.merge_hosts_button(look, cx);
        let menu = self.header_menu_button(size, icon, cx);
        if sweep.is_none() && fold.is_none() && pause.is_none() && merge.is_none() && menu.is_none()
        {
            return None;
        }
        let has_menu = menu.is_some();
        let row = div()
            .flex_none()
            .row()
            .items_center()
            .gap(px(2.))
            // The rightmost icon's edge lines up with the rows' status column.
            .me(px((look.content_x() - (size - icon) / 2.).max(0.)))
            .children(sweep)
            .children(fold)
            .children(pause)
            .children(merge)
            .children(menu);
        #[cfg(any(test, feature = "integration-test"))]
        let row = row.when(has_menu, |row| {
            row.on_children_prepainted(|children, window, cx| {
                use crate::sidebar::layout_tests::SidebarMenuButton;
                let mask = window.content_mask().bounds;
                cx.default_global::<SidebarMenuButton>().0 = children
                    .last()
                    .copied()
                    .filter(|bounds| bounds.intersect(&mask) == *bounds);
            })
        });
        #[cfg(not(any(test, feature = "integration-test")))]
        let _ = has_menu;
        Some(row)
    }

    /// The button beside the list's heading, or `None` with fewer than two
    /// hosts headed.
    fn fold_hosts_button(
        &self,
        look: SidebarLook,
        cx: &mut Context<Self>,
    ) -> Option<Stateful<Div>> {
        if self.merge_hosts_active() && self.config.layout.mode.lists_workspaces() {
            return None;
        }
        let folded = self.hosts_folded(cx)?;
        let font = &self.config.sidebar;
        let theme = &self.theme;
        let height = line_height(font) + 2. * look.density.header_padding();
        let size = scaled(font, 20.).min(height - 2.);
        let icon = scaled(font, 12.);
        let label: SharedString = if folded {
            fl!("sidebar-expand-all-hosts")
        } else {
            fl!("sidebar-collapse-all-hosts")
        }
        .into();
        let (foreground, surface) = (theme.foreground, theme.surface);
        let hint = label.clone();
        let button = div()
            .id("sidebar-fold-hosts")
            .debug_selector(|| "sidebar-fold-hosts".into());
        Some(
            // A keyboard stop, as the sidebar's other buttons are.
            self.sidebar_button(button, label)
                .flex_none()
                .size(px(size))
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(corners::SMALL))
                .cursor_pointer()
                .hover(|style| style.bg(rgb(theme.active)))
                .tooltip(move |_, cx| {
                    cx.new(|_| crate::usage::Hint {
                        text: hint.clone(),
                        foreground,
                        surface,
                    })
                    .into()
                })
                .on_click(cx.listener(|this, _, _, cx| {
                    cx.stop_propagation();
                    this.toggle_all_devices(cx);
                }))
                .child(
                    svg()
                        .path(if folded {
                            "icons/expand-all.svg"
                        } else {
                            "icons/collapse-all.svg"
                        })
                        .size(px(icon))
                        .text_color(rgb(theme.muted)),
                ),
        )
    }

    /// The button beside the list's heading that pauses every saved remote
    /// device (leaving Local running), or resumes them all when every one of
    /// them is already paused. `None` when no remote device can be paused.
    fn pause_remote_button(
        &self,
        look: SidebarLook,
        cx: &mut Context<Self>,
    ) -> Option<Stateful<Div>> {
        let all_paused = self.remote_devices_paused()?;
        let font = &self.config.sidebar;
        let theme = &self.theme;
        let height = line_height(font) + 2. * look.density.header_padding();
        let size = scaled(font, 20.).min(height - 2.);
        let icon = scaled(font, 12.);
        let label: SharedString = if all_paused {
            fl!("sidebar-resume-all-remote")
        } else {
            fl!("sidebar-pause-all-but-local")
        }
        .into();
        let (foreground, surface) = (theme.foreground, theme.surface);
        let hint = label.clone();
        let button = div()
            .id("sidebar-pause-remote")
            .debug_selector(|| "sidebar-pause-remote".into());
        Some(
            self.sidebar_button(button, label)
                .flex_none()
                .size(px(size))
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(corners::SMALL))
                .cursor_pointer()
                .hover(|style| style.bg(rgb(theme.active)))
                .tooltip(move |_, cx| {
                    cx.new(|_| crate::usage::Hint {
                        text: hint.clone(),
                        foreground,
                        surface,
                    })
                    .into()
                })
                .on_click(cx.listener(|this, _, _, cx| {
                    cx.stop_propagation();
                    this.toggle_remote_devices_paused(cx);
                }))
                .child(
                    svg()
                        .path(if all_paused {
                            "icons/play.svg"
                        } else {
                            "icons/pause.svg"
                        })
                        .size(px(icon))
                        .text_color(rgb(if all_paused {
                            theme.subtext()
                        } else {
                            theme.muted
                        })),
                ),
        )
    }
}
