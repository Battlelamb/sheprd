//! Shared headings for the sidebar's workspace and agent sections.

use crate::{
    config::{FontConfig, Theme},
    direction::Logical,
    i18n::fl,
    sidebar::{label_text, layout::SidebarLook, line_height, search::Heading},
    window::SheprdWindow,
};
use gpui::{prelude::*, *};

/// A section's heading: `key` names its debug selectors, `label` is its
/// text, cased as the look's headers are.
pub(in crate::sidebar) fn header(
    key: &'static str,
    label: &str,
    font: &FontConfig,
    theme: &Theme,
    look: SidebarLook,
) -> Div {
    div()
        .debug_selector(|| format!("header-{key}"))
        .flex_none()
        .h(px(line_height(font) + 2. * look.density.header_padding()))
        .px(px(look.content_x()))
        .row()
        .items_center()
        .text_size(px(font.size))
        .text_color(rgb(theme.muted))
        .child(
            div()
                .debug_selector(|| format!("header-label-{key}"))
                .child(label_text(&look.header_label(label))),
        )
}

pub(super) struct SpacesFrame {
    pub(super) devices: bool,
    pub(super) headed: bool,
    pub(super) searchable: bool,
    pub(super) tree_search: bool,
    pub(super) hosted_header: bool,
    pub(super) look: SidebarLook,
}

impl SheprdWindow {
    /// Leave room for the title, sidebar toggle and Moonframe's Groups button.
    /// On narrow sidebars the actions get their own heading above search.
    pub(in crate::sidebar) fn spaces_actions_in_title(&self, window: &Window) -> bool {
        let merge = self.config.features.moonframe_layouts && self.endpoints.len() > 1;
        self.activity_bar_leads()
            && self.config.layout.mode.lists_workspaces()
            && self.config.show_sidebar_search
            && self.expanded_sidebar_width(window)
                >= crate::sidebar::scaled(&self.config.sidebar, if merge { 296. } else { 224. })
    }

    /// Wraps the Spaces/Devices scroll list with its heading, search field,
    /// tag switch, drop-zone overlay, and pinned host header.
    pub(super) fn spaces_section(
        &self,
        frame: SpacesFrame,
        spaces: Stateful<Div>,
        search: Option<Stateful<Div>>,
        pinned_host: Option<Stateful<Div>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let font = &self.config.sidebar;
        let theme = &self.theme;
        let actions = if frame.hosted_header || self.spaces_actions_in_title(window) {
            None
        } else {
            self.sidebar_heading_buttons(frame.look, cx)
        };
        let toolbar =
            (!frame.hosted_header && (!frame.searchable || actions.is_some())).then(|| {
                let tree = frame
                    .tree_search
                    .then(|| self.search_heading(Heading::DeviceTree, frame.look, window, cx))
                    .flatten();
                let label = tree.unwrap_or_else(|| {
                    let (key, label) = if frame.devices {
                        ("devices", fl!("sidebar-header-devices"))
                    } else if frame.searchable {
                        ("spaces-actions", fl!("sidebar-header-spaces"))
                    } else {
                        ("spaces", fl!("sidebar-header-spaces"))
                    };
                    header(key, &label, font, theme, frame.look).overflow_hidden()
                });
                let new_btn = (!frame.searchable && !frame.devices).then(|| {
                    let size = crate::sidebar::scaled(font, 20.)
                        .min(line_height(font) + 2. * frame.look.density.header_padding() - 2.);
                    let icon = crate::sidebar::scaled(font, 12.);
                    let active = self.new_space_top_button_open();
                    let fill = if active {
                        theme.primary()
                    } else {
                        theme.foreground
                    };
                    let glyph = theme.text_on(fill);
                    let button = div()
                        .id("sidebar-new-space")
                        .debug_selector(|| "sidebar-new-space".into());
                    self.sidebar_button(button, fl!("sidebar-new-workspace"))
                        .flex_none()
                        .size(px(size))
                        .me(px(frame.look.content_x().max(4.)))
                        .flex()
                        .items_center()
                        .justify_center()
                        .rounded(px(crate::config::corners::SMALL))
                        .bg(rgb(fill))
                        .cursor_pointer()
                        .hover(|style| style.opacity(0.86))
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .on_click(cx.listener(|this, _, window, cx| {
                            cx.stop_propagation();
                            this.open_new_space_modal(None, window, cx);
                        }))
                        .child(
                            svg()
                                .path("icons/plus.svg")
                                .size(px(icon))
                                .flex_none()
                                .text_color(rgb(glyph)),
                        )
                });
                div()
                    .row()
                    .items_center()
                    .flex_none()
                    .child(label.flex_1().min_w_0())
                    .children(actions)
                    .children(new_btn)
            });
        div()
            .debug_selector(|| "spaces-section".into())
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .overflow_hidden()
            .children(toolbar)
            .when(frame.searchable, |section| {
                section.children(self.search_heading(Heading::Spaces, frame.look, window, cx))
            })
            .children(frame.headed.then(|| self.tag_switch(cx)).flatten())
            // The wrapper clips the pinned header as the next host's
            // pushes it up, so it never paints over the title above.
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .flex_col()
                    .overflow_hidden()
                    .map(|list| {
                        if self.showing_host_drop_zones(cx) {
                            list.child(self.render_host_drop_zones(frame.look, cx))
                        } else {
                            match search {
                                Some(results) => list.child(results),
                                None => list
                                    .child(spaces)
                                    .children(pinned_host.map(crate::mark_layer::covering)),
                            }
                        }
                    }),
            )
    }
}
