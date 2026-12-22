//! The headings of the user's groups in the Spaces list (see
//! `sidebar::group_sections`), and the rows they sit among.

use crate::{
    SheprdWindow,
    endpoint::Endpoint,
    i18n::fl,
    project_activity::DeviceActivity,
    sidebar::{
        HOST_ARROW_WIDTH,
        agents::Indicators,
        group_sections::{self, GroupHeading, Heading},
        hosted::{group_actions, project_groups::Groups},
        label_text,
        layout::SidebarLook,
        line_height,
        older::{Entry, Folded, OlderFold},
        scaled,
    },
};
use gpui::{prelude::*, *};
use sheprd_session::Workspace;
use std::collections::HashSet;

/// A device's rows with its group headings among them.
pub(in crate::sidebar) struct Sectioned {
    pub(in crate::sidebar) entries: Vec<Entry>,
    pub(super) older: Vec<OlderFold>,
    /// Each heading and the position in `entries` it sits above.
    pub(super) headings: Vec<(usize, Heading)>,
    /// How many of `entries`, from the first, the groups hold. They keep
    /// their place while a row is dragged, as the daemon's order does not
    /// decide it.
    pub(super) sectioned: usize,
}

/// `units` with the first `sectioned` rows, the groups', taken out of a
/// drag's preview.
pub(super) fn draggable(mut units: Vec<Option<usize>>, sectioned: usize) -> Vec<Option<usize>> {
    for unit in units.iter_mut().take(sectioned) {
        *unit = None;
    }
    units
}

impl SheprdWindow {
    /// `endpoint`'s visible rows: its groups' first, then the rest with each
    /// repository's dormant worktrees behind its "N older" row.
    pub(in crate::sidebar) fn sectioned_rows(
        &self,
        endpoint: &Endpoint,
        workspaces: &[Workspace],
        collapsed: &HashSet<String>,
        activity: Option<&DeviceActivity<'_>>,
        cx: &App,
    ) -> Sectioned {
        let sections = group_sections::arrange(
            workspaces,
            collapsed,
            &self.config.sidebar_style.workspace_groups,
            group_actions::for_endpoint(endpoint, cx),
        );
        let Folded { entries, folds } = self.fold_older_rows(
            &endpoint.id,
            workspaces,
            sections.rest,
            activity,
            collapsed,
            cx,
        );
        let sectioned = sections.sections.len();
        let older = folds
            .into_iter()
            .map(|fold| OlderFold {
                before: fold.before + sectioned,
                ..fold
            })
            .collect();
        let mut rows = sections.sections;
        rows.extend(entries);
        Sectioned {
            entries: rows,
            older,
            headings: sections.headings,
            sectioned,
        }
    }

    /// The heading `heading` draws: a group's folds it on a click and opens
    /// its menu on a right click; the rest's only labels what follows.
    pub(super) fn group_heading(
        &self,
        heading: &Heading,
        indicators: Indicators,
        look: SidebarLook,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let font = &self.config.sidebar;
        let theme = &self.theme;
        let Heading::Group(group) = heading else {
            return div()
                .debug_selector(|| "group-heading-rest".into())
                .flex_none()
                .px(px(look.content_x()))
                .pt_2()
                .text_size(px(font.size - 3.))
                .text_color(rgb(theme.muted))
                .child(fl!("sidebar-groups-by-repository").to_uppercase())
                .into_any_element();
        };
        let GroupHeading {
            id,
            name,
            icon,
            hue,
            count,
            folded,
            statuses,
        } = group;
        let id = *id;
        let color = hue.map_or(theme.muted, |hue| {
            theme.ink(theme.palette[usize::from(hue)])
        });
        let mark = scaled(font, 11.);
        let selector = format!("group-heading-{id}");
        let spoken = if *folded {
            fl!("sidebar-group-folded", group = name.as_str())
        } else {
            name.clone()
        };
        let dots = statuses.iter().filter(|_| *folded).map(|&status| {
            div()
                .flex_none()
                .size(px(scaled(font, 6.)))
                .rounded_full()
                .bg(rgb(indicators.color(status)))
        });
        div()
            .id(SharedString::from(selector.clone()))
            .debug_selector(move || selector.clone())
            .role(Role::Button)
            .aria_label(SharedString::from(spoken))
            .cursor_pointer()
            .on_click(cx.listener(move |_, _, _, cx| {
                if cx.try_global::<Groups>().is_some() {
                    cx.global_mut::<Groups>().toggle(id);
                    cx.notify();
                }
            }))
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                    cx.stop_propagation();
                    this.open_space_group_menu(id, event.position, window, cx);
                }),
            )
            .flex()
            .flex_none()
            .items_center()
            .gap(px(look.density.host_gap()))
            .px(px(look.content_x()))
            .pt_1()
            .h(px(line_height(font) + 4.))
            .hover(|row| row.bg(rgb(theme.surface)))
            .child(
                div()
                    .flex_none()
                    .w(px(scaled(font, HOST_ARROW_WIDTH)))
                    .text_color(rgb(theme.muted))
                    .child(label_text(if *folded {
                        crate::direction::glyph("\u{25b8}")
                    } else {
                        "\u{25be}"
                    })),
            )
            .child(match icon {
                Some(icon) => svg()
                    .flex_none()
                    .size(px(mark))
                    .path(icon.path())
                    .text_color(rgb(color))
                    .into_any_element(),
                None => div()
                    .flex_none()
                    .size(px(scaled(font, 7.)))
                    .rounded(px(2.))
                    .bg(rgb(color))
                    .into_any_element(),
            })
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(name.clone()),
            )
            .children(dots)
            .child(
                div()
                    .flex_none()
                    .text_size(px(font.size - 2.))
                    .text_color(rgb(theme.subtext()))
                    .child(count.to_string()), // i18n: data
            )
            .into_any_element()
    }
}
