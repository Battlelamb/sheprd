//! Small pieces every page is made of.

use super::theme::{Palette, RADIUS};
use gpui::{
    AnyElement, App, Div, ElementId, FontWeight, Hsla, IntoElement, Role, SharedString, Stateful,
    Svg, Window, div, prelude::*, px, svg,
};
use gpui_kit::component::tooltip::Tooltip;
use sheprd_vm_menubar::overview::{Driving, MachineView, Place, Who};

pub(crate) fn icon(path: impl Into<SharedString>, color: Hsla) -> Svg {
    svg().path(path).size(px(15.)).flex_none().text_color(color)
}

/// How much a button asks for attention.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Weight {
    Plain,
    /// The one thing to do next.
    Primary,
    Danger,
}

/// A button. The caller adds `on_click`; a disabled one takes none.
pub(crate) fn button(
    id: impl Into<ElementId>,
    icon_path: Option<&'static str>,
    label: impl Into<SharedString>,
    weight: Weight,
    enabled: bool,
    colors: &Palette,
) -> Stateful<Div> {
    let label = label.into();
    let (ink, fill, hover) = match weight {
        Weight::Primary => (colors.on_you, colors.you, colors.you.opacity(0.88)),
        Weight::Danger => (colors.danger, colors.card, colors.hover),
        Weight::Plain => (colors.ink, colors.card, colors.hover),
    };
    let ring = colors.agent;
    div()
        .id(id)
        .role(Role::Button)
        .aria_label(label.clone())
        .flex()
        .flex_none()
        .items_center()
        .gap(px(6.))
        .h(px(28.))
        .px(px(11.))
        .rounded(RADIUS)
        .border_1()
        .border_color(if weight == Weight::Primary {
            colors.you
        } else {
            colors.line
        })
        .bg(fill)
        .text_color(ink)
        .whitespace_nowrap()
        .when(weight == Weight::Primary, |button| {
            button.font_weight(FontWeight::SEMIBOLD)
        })
        .when(enabled, |button| {
            button
                .tab_index(0)
                .cursor_pointer()
                .hover(move |style| style.bg(hover))
                .focus_visible(move |style| style.border_color(ring))
        })
        .when(!enabled, |button| button.opacity(0.5))
        .children(icon_path.map(|path| icon(path, ink)))
        .child(label)
}

/// A square button with only an icon; its label shows on hover.
pub(crate) fn icon_button(
    id: impl Into<ElementId>,
    path: &'static str,
    label: &'static str,
    weight: Weight,
    colors: &Palette,
) -> Stateful<Div> {
    let ink = if weight == Weight::Danger {
        colors.danger
    } else {
        colors.ink
    };
    let (hover, ring) = (colors.hover, colors.agent);
    div()
        .id(id)
        .role(Role::Button)
        .aria_label(label)
        .tab_index(0)
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .size(px(28.))
        .rounded(RADIUS)
        .border_1()
        .border_color(colors.line)
        .bg(colors.card)
        .cursor_pointer()
        .hover(move |style| style.bg(hover))
        .focus_visible(move |style| style.border_color(ring))
        .tooltip(tip(label))
        .child(icon(path, ink))
}

pub(crate) fn tip(
    text: impl Into<SharedString>,
) -> impl Fn(&mut Window, &mut App) -> gpui::AnyView + 'static {
    let text = text.into();
    move |window, cx| Tooltip::new(text.clone()).build(window, cx)
}

/// The dot before a machine's name: green while it runs, amber while it
/// changes, an outline when stopped, half filled when suspended.
pub(crate) fn state_dot(machine: &MachineView, colors: &Palette) -> AnyElement {
    let dot = div().flex_none().size(px(8.)).rounded_full();
    if machine.is_running() {
        dot.bg(colors.running).into_any_element()
    } else if machine.is_live() {
        dot.bg(colors.need).into_any_element()
    } else {
        dot.border_1()
            .border_color(colors.faint)
            .overflow_hidden()
            .when(machine.saved, |dot| {
                dot.child(div().h_full().w(px(3.)).bg(colors.faint))
            })
            .into_any_element()
    }
}

/// Who drives, in the color of their kind.
pub(crate) fn who_chip(
    driving: Driving,
    icon_path: &'static str,
    label: impl Into<SharedString>,
    colors: &Palette,
) -> Div {
    let (ink, wash) = colors.driving(driving);
    div()
        .flex()
        .items_center()
        .gap(px(6.))
        .h(px(22.))
        .px(px(8.))
        .max_w_full()
        .rounded(px(6.))
        .bg(wash)
        .text_color(ink)
        .text_size(px(12.))
        .font_weight(FontWeight::MEDIUM)
        .child(icon(icon_path, ink).size(px(13.)))
        .child(div().truncate().child(label.into()))
}

/// The chip for a machine now, or plain words when nobody drives it.
pub(crate) fn machine_chip(machine: &MachineView, colors: &Palette) -> Div {
    match &machine.who {
        Some(who) => {
            let icon = if who.kind == Driving::NeedsYou {
                "icons/hand.svg"
            } else {
                who.icon
            };
            div()
                .flex()
                .max_w_full()
                .child(who_chip(who.kind, icon, machine.who_label(), colors))
        }
        None => div()
            .text_size(px(12.))
            .text_color(colors.faint)
            .child(machine.who_label()),
    }
}

/// `forecast / week-view`, the project standing out.
pub(crate) fn place_line(who: &Who, colors: &Palette) -> Option<Div> {
    if who.kind == Driving::You {
        return None;
    }
    Some(match &who.place {
        Some(Place { project, worktree }) => div()
            .flex()
            .gap(px(4.))
            .min_w_0()
            .child(
                div()
                    .flex_none()
                    .max_w(gpui::relative(0.6))
                    .truncate()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(project.clone()),
            )
            .children(worktree.as_ref().map(|worktree| {
                div()
                    .min_w_0()
                    .truncate()
                    .text_color(colors.sub)
                    .child(format!("/ {worktree}"))
            })),
        None => div()
            .text_color(colors.faint)
            .child(sheprd_vm_menubar::overview::NO_PROJECT),
    })
}

/// A heading over part of a page.
pub(crate) fn section(title: impl Into<SharedString>) -> Div {
    div()
        .text_size(px(13.))
        .font_weight(FontWeight::SEMIBOLD)
        .child(title.into())
}

/// A few choices side by side, one of them chosen.
pub(crate) fn segments<T: Clone + PartialEq + 'static, L: Clone + Into<SharedString>>(
    id: &'static str,
    choices: &[(T, L)],
    chosen: T,
    colors: &Palette,
    choose: impl Fn(T, &mut Window, &mut App) + Clone + 'static,
) -> Div {
    let (ring, ink) = (colors.agent, colors.ink);
    div()
        .flex()
        .flex_none()
        .p(px(2.))
        .rounded(RADIUS)
        .bg(colors.side)
        .children(choices.iter().enumerate().map(|(index, (value, label))| {
            let (value, choose) = (value.clone(), choose.clone());
            let label: SharedString = label.clone().into();
            let on = value == chosen;
            div()
                .id((id, index))
                .role(Role::Button)
                .aria_label(label.clone())
                .aria_selected(on)
                .tab_index(0)
                .px(px(10.))
                .py(px(3.))
                .rounded(px(5.))
                .border_1()
                .border_color(gpui::transparent_black())
                .focus_visible(move |style| style.border_color(ring))
                .cursor_pointer()
                .text_color(if on { colors.ink } else { colors.sub })
                .when(on, |segment| segment.bg(colors.selected))
                .when(!on, |segment| segment.hover(move |s| s.text_color(ink)))
                .child(label)
                .on_click(move |_, window, cx| choose(value.clone(), window, cx))
        }))
}
