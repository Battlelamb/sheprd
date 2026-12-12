//! Draws the larger elements (`sheprd_mods::Card` and those it holds) in
//! one of four looks. A card sets the look for everything inside it.

mod chart;
mod controls;

use super::{Axis, Painter, accent, tone};
use crate::{
    SheprdWindow,
    config::{Theme, corners, mix},
    fonts::StyledFont,
    i18n::fl,
};
use gpui::{prelude::*, *};
use sheprd_mods::{Action, Align, Card, Code, Data, Look, Metric, Node, Size, Table, TableRow};

/// Lines between parts, quiet on any theme.
fn line(theme: &Theme) -> Rgba {
    rgb(mix(theme.background, theme.foreground, 14))
}

/// What empty tracks and code sit on, by how far it stands off.
fn wash(theme: &Theme, percent: u32) -> Rgba {
    rgb(mix(theme.background, theme.foreground, percent))
}

/// Who a control belongs to, for the closure that answers it.
#[derive(Clone)]
pub(super) struct Origin {
    name: String,
    pane: Option<String>,
    component: Option<super::ComponentKey>,
}

impl Origin {
    pub(super) fn send(
        &self,
        view: &mut SheprdWindow,
        msg: Data,
        window: &mut Window,
        cx: &mut Context<SheprdWindow>,
    ) {
        let target = (self.name.as_str(), self.pane.as_deref(), self.component);
        view.painted_action(target, &Action::Message(msg), window, cx);
    }

    /// Whether what is drawn now answers every message sent so far.
    fn answered(&self, view: &SheprdWindow) -> bool {
        match (self.component, self.pane.as_deref()) {
            (Some(key), Some(pane)) => view
                .chats
                .pane(pane)
                .is_some_and(|chat| chat.widgets.luau.answered(key)),
            (None, Some(pane)) if self.name == super::CHAT_RAIL_TARGET => {
                view.mods.chat_rail.answered(pane)
            }
            _ => view.mods.answered(&self.name),
        }
    }

    /// One control of this view by its `id`, whatever else the view draws.
    fn key(&self, id: &str) -> String {
        format!("{}\0{:?}\0{:?}\0{id}", self.name, self.pane, self.component)
    }
}

impl Painter<'_> {
    pub(super) fn origin(&self) -> Origin {
        Origin {
            name: self.name.to_owned(),
            pane: self.pane.map(str::to_owned),
            component: self.component,
        }
    }

    /// The corner radius of controls and tiles in this look.
    fn radius(&self, rounded: f32) -> Pixels {
        px(if self.look == Look::Instrument {
            0.
        } else {
            rounded
        })
    }

    /// The card's look: the person's, when they pinned one for what agents
    /// draw, then the card's own.
    fn card_look(&self, card: &Card) -> Look {
        self.component
            .and(self.view.config.chat.component_look.pinned())
            .or(card.look)
            .unwrap_or(Look::Card)
    }

    pub(super) fn card(&self, card: &Card, id: &str, cx: &mut Context<SheprdWindow>) -> AnyElement {
        let look = self.card_look(card);
        let painter = Painter { look, ..*self };
        painter.framed(card, id, cx)
    }

    fn framed(&self, card: &Card, id: &str, cx: &mut Context<SheprdWindow>) -> AnyElement {
        let theme = self.theme;
        let look = self.look;
        let line = line(theme);
        let pad = px(12.);
        let title = (card.title.is_some() || card.icon.is_some()).then(|| {
            div()
                .flex()
                .items_center()
                .gap(px(8.))
                .min_w_0()
                .font_weight(FontWeight::SEMIBOLD)
                .when(look == Look::Quiet, |title| {
                    title.text_size(px(self.text_size(Size::Large)))
                })
                .children(
                    card.icon
                        .as_ref()
                        .map(|icon| self.icon(icon, accent(theme))),
                )
                .children(
                    card.title
                        .clone()
                        .map(|text| div().min_w_0().child(SharedString::from(text))),
                )
        });
        let body: Vec<AnyElement> = card
            .children
            .iter()
            .enumerate()
            .map(|(index, child)| {
                let drawn = self.node(child, &format!("{id}-{index}"), Axis::Column, cx);
                let part = div().min_w_0().w_full();
                match look {
                    Look::Quiet => part.child(drawn),
                    // A table runs edge to edge; the rest keeps off the frame.
                    Look::Card | Look::Instrument if matches!(child, Node::Table(_)) => part
                        .when(index > 0, |part| part.border_t_1().border_color(line))
                        .child(drawn),
                    Look::Card => part.px(pad).py(px(9.)).child(drawn),
                    Look::Instrument => part.px(px(8.)).py(px(6.)).child(drawn),
                    Look::Tiles if tiled_itself(child) => part.child(drawn),
                    Look::Tiles => part
                        .when(!matches!(child, Node::Table(_)), |part| part.p(pad))
                        .rounded(px(corners::PANEL))
                        .bg(rgb(theme.surface))
                        .child(drawn),
                }
                .into_any_element()
            })
            .collect();
        let footer = (!card.footer.is_empty()).then(|| {
            let grows = card.footer.iter().any(grows);
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .when(!grows, |footer| footer.justify_end())
                .gap(px(8.))
                .children(card.footer.iter().enumerate().map(|(index, child)| {
                    let drawn = self.node(child, &format!("{id}-foot-{index}"), Axis::Row, cx);
                    let part = div().child(drawn);
                    if self::grows(child) {
                        part.flex_1().min_w(px(120.))
                    } else {
                        part.flex_none()
                    }
                }))
        });
        let column = div()
            .debug_selector(move || format!("kit-card-{}", look.name()))
            .flex()
            .flex_col()
            .min_w_0()
            .w_full()
            .text_color(rgb(theme.foreground));
        let frame = px(corners::PANEL - 1.);
        match look {
            Look::Quiet => column
                .gap(px(12.))
                .children(title)
                .children(body)
                .children(footer),
            Look::Card => column
                .rounded(px(corners::PANEL))
                .border_1()
                .border_color(line)
                .bg(rgb(theme.background))
                .children(title.map(|title| {
                    title
                        .px(pad)
                        .py(px(9.))
                        .rounded_t(frame)
                        .bg(rgb(theme.surface))
                        .border_b_1()
                        .border_color(line)
                }))
                .children(body)
                .children(footer.map(|footer| {
                    footer
                        .p(px(10.))
                        .rounded_b(frame)
                        .bg(rgb(theme.surface))
                        .border_t_1()
                        .border_color(line)
                })),
            Look::Tiles => column
                .gap(px(8.))
                .children(title)
                .children(body)
                .children(footer.map(|footer| {
                    footer
                        .p(px(8.))
                        .rounded(px(corners::PANEL))
                        .bg(rgb(theme.surface))
                })),
            Look::Instrument => column
                .gap(px(8.))
                .text_font(&self.view.config.terminal)
                .text_size(px(self.size - 1.))
                .children(title)
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .border_1()
                        .border_color(line)
                        .children(body),
                )
                .children(footer),
        }
        .into_any_element()
    }

    pub(super) fn metric(&self, metric: &Metric) -> AnyElement {
        let theme = self.theme;
        let value = div()
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(tone(theme, metric.tone))
            .child(SharedString::from(metric.value.clone()));
        let label = div()
            .min_w_0()
            .text_color(rgb(theme.subtext()))
            .child(SharedString::from(metric.label.clone()));
        if self.look == Look::Tiles {
            div()
                .w_full()
                .flex()
                .flex_col()
                .px(px(12.))
                .py(px(8.))
                .rounded(px(corners::PANEL))
                .bg(rgb(theme.surface))
                .child(
                    value
                        .text_size(px(self.size * 1.9))
                        .line_height(px(self.size * 2.4)),
                )
                .child(label)
        } else {
            div()
                .flex()
                .items_baseline()
                .gap(px(5.))
                .child(value)
                .child(label)
        }
        .into_any_element()
    }

    pub(super) fn table(
        &self,
        table: &Table,
        id: &str,
        cx: &mut Context<SheprdWindow>,
    ) -> AnyElement {
        let theme = self.theme;
        let line = line(theme);
        let checks = table.rows.iter().any(|row| row.selected.is_some());
        let dense = self.look == Look::Instrument;
        let pad = match self.look {
            Look::Quiet => 0.,
            Look::Card | Look::Tiles => 12.,
            Look::Instrument => 8.,
        };
        let rooms: Vec<_> = (0..table.columns.len())
            .map(|index| room(table, index))
            .collect();
        let cell = |index: usize| {
            let column = &table.columns[index];
            let mut cell = div()
                .flex()
                .flex_1()
                .flex_basis(px(rooms[index].floor * self.size))
                .min_w_0()
                .items_center();
            cell.style().flex_grow = Some(column.width as f32 * rooms[index].share);
            match column.align {
                Align::End => cell.justify_end().text_right(),
                Align::Center => cell.justify_center().text_center(),
                Align::Start | Align::Stretch => cell,
            }
        };
        let row = || {
            div()
                .flex()
                .items_center()
                .gap(px(10.))
                .px(px(pad))
                .py(px(if dense { 3. } else { 7. }))
        };
        let titled = table.columns.iter().any(|column| !column.title.is_empty());
        let header = titled.then(|| {
            row()
                .border_b_1()
                .border_color(line)
                .when(dense, |head| head.bg(rgb(theme.surface)))
                .text_size(px(self.text_size(Size::Small)))
                .text_color(rgb(theme.subtext()))
                .when(checks, |head| head.child(div().flex_none().size(px(15.))))
                .children(table.columns.iter().enumerate().map(|(index, column)| {
                    cell(index).child(SharedString::from(column.title.clone()))
                }))
        });
        div()
            .debug_selector(|| "kit-table".into())
            .flex()
            .flex_col()
            .w_full()
            .children(header)
            .children(table.rows.iter().enumerate().map(|(index, data)| {
                let cells = data.cells.iter().enumerate().map(|(column, node)| {
                    let drawn = self.node(node, &format!("{id}-{index}-{column}"), Axis::Row, cx);
                    let held = div().min_w_0().child(drawn);
                    cell(column).child(if grows(node) { held.w_full() } else { held })
                });
                let drawn = row()
                    .when(index > 0, |row| row.border_t_1().border_color(line))
                    .when(checks, |row| row.child(self.check_box(data.selected)))
                    .children(cells.collect::<Vec<_>>());
                self.pressable(drawn, data, format!("{id}-row-{index}"), cx)
            }))
            .into_any_element()
    }

    /// A table's row, which a click sends when it has a message.
    fn pressable(
        &self,
        row: Div,
        data: &TableRow,
        id: String,
        cx: &mut Context<SheprdWindow>,
    ) -> AnyElement {
        let theme = self.theme;
        let picked = data.selected == Some(true) && self.look != Look::Quiet;
        let row = row.when(picked, |row| row.bg(accent(theme).opacity(0.08)));
        let Some(msg) = data.msg.clone() else {
            return row.into_any_element();
        };
        let origin = self.origin();
        let hover = wash(theme, 6);
        let selector = id.clone();
        let row = self
            .stop(row.id(SharedString::from(id)))
            .debug_selector(move || selector.clone())
            .cursor_pointer()
            .hover(move |row| row.bg(hover))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click(cx.listener(move |view, _: &ClickEvent, window, cx| {
                cx.stop_propagation();
                origin.send(view, msg.clone(), window, cx);
            }));
        match data.selected {
            Some(on) => row.role(Role::CheckBox).aria_toggled(on.into()),
            None => row.role(Role::Button),
        }
        .into_any_element()
    }

    fn check_box(&self, selected: Option<bool>) -> Div {
        let theme = self.theme;
        let fill = theme.primary();
        let base = div().flex_none().size(px(15.));
        let Some(on) = selected else {
            return base;
        };
        base.flex()
            .items_center()
            .justify_center()
            .rounded(self.radius(corners::SMALL))
            .border_1()
            .border_color(rgb(if on { fill } else { theme.muted }))
            .when(on, |mark| {
                mark.bg(rgb(fill)).child(
                    svg()
                        .path("icons/check.svg")
                        .size(px(11.))
                        .text_color(rgb(theme.text_on(fill))),
                )
            })
    }

    pub(super) fn code(&self, code: &Code, id: &str, cx: &mut Context<SheprdWindow>) -> AnyElement {
        let theme = self.theme;
        let text = code.text.clone();
        div()
            .debug_selector(|| "kit-code".into())
            .flex()
            .items_start()
            .gap(px(8.))
            .min_w_0()
            .p(px(10.))
            .rounded(self.radius(corners::CONTROL))
            .bg(wash(theme, 6))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .text_font(&self.view.config.terminal)
                    .text_size(px(self.size - 1.))
                    .child(SharedString::from(code.text.trim_end().to_owned())),
            )
            .child(
                self.stop(div().id(SharedString::from(format!("{id}-copy"))))
                    .role(Role::Button)
                    .aria_label(fl!("chat-copy-code-label"))
                    .flex_none()
                    .p(px(3.))
                    .rounded(px(corners::SMALL))
                    .cursor_pointer()
                    .hover(|button| button.bg(rgb(theme.active)))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(cx.listener(move |view, _: &ClickEvent, _, cx| {
                        cx.stop_propagation();
                        crate::window::clipboard::write::write_item(
                            ClipboardItem::new_string(text.clone()),
                            cx,
                        );
                        let copied = fl!("chat-copy-code-done");
                        view.show_flash(crate::window::Flash::success(copied), cx);
                    }))
                    .child(
                        svg()
                            .path("icons/copy.svg")
                            .size(px(13.))
                            .text_color(rgb(theme.subtext())),
                    ),
            )
            .into_any_element()
    }
}

/// How a table's column is sized, before its own `width`.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Room {
    /// Taken first, in ems. Given up when nothing else fits.
    floor: f32,
    /// How much of what is left its `width` counts for.
    share: f32,
}

/// Room for a column's short cells whole and for the words of its longer
/// ones, so a narrow pane wraps titles rather than breaking "#2101" or
/// "Running"; what is left goes mostly to the columns with longer cells.
/// Estimated from character counts.
fn room(table: &Table, index: usize) -> Room {
    const WHOLE: usize = 8;
    const WORD: usize = 14;
    const EM: f32 = 0.62;
    /// For a column that already fits.
    const FITTED: f32 = 0.2;
    let words = |text: &str| {
        let whole = text.chars().count();
        let longest = text.split_whitespace().map(|word| word.chars().count());
        let longest = longest.max().unwrap_or(0);
        if whole <= WHOLE {
            (whole as f32 * EM, true)
        } else {
            (
                longest.min(WORD) as f32 * EM,
                whole == longest && whole <= WORD,
            )
        }
    };
    let title = table.columns.get(index).map(|column| words(&column.title));
    let cells = table.rows.iter().filter_map(|row| row.cells.get(index));
    let cells = cells.map(|node| match node {
        Node::Text(text) => words(&text.text),
        Node::Link(link) => words(&link.label),
        // Its own padding on both sides.
        Node::Badge(badge) => {
            let (floor, fits) = words(&badge.text);
            (floor + 1., fits)
        }
        // Sized by itself, so it may need whatever there is.
        _ => (0., false),
    });
    let (floor, fits) = title
        .into_iter()
        .chain(cells)
        .fold((0_f32, true), |(floor, fits), (cell, fit)| {
            (floor.max(cell), fits && fit)
        });
    Room {
        floor,
        share: if fits { FITTED } else { 1. },
    }
}

/// Elements that fill a row rather than keep their natural width.
pub(super) fn grows(node: &Node) -> bool {
    matches!(
        node,
        Node::Card(_)
            | Node::Chart(_)
            | Node::Code(_)
            | Node::Diagram(_)
            | Node::Input(_)
            | Node::Meter(_)
            | Node::Progress(_)
            | Node::Slider(_)
            | Node::Table(_)
    )
}

/// What a tiled card sets straight on its own ground: titles, tabs, and
/// metrics, which are tiles themselves.
fn tiled_itself(node: &Node) -> bool {
    match node {
        Node::Card(_) | Node::Divider | Node::Metric(_) | Node::Tabs(_) | Node::Text(_) => true,
        Node::Row(row) => row
            .children
            .iter()
            .any(|child| matches!(child, Node::Metric(_))),
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::room;
    use sheprd_mods::{Component, Node};

    #[test]
    fn short_cells_keep_their_width_and_long_ones_only_their_words() -> sheprd_mods::Result<()> {
        let component = Component::load(
            r##"local ui = require("@sheprd/ui")
            return sheprd.mod { view = function()
                return ui.table { columns = { "PR", "Title", "CI", "" }, rows = {
                    { "#2101", "Answer vault requests", ui.badge { text = "Running" }, "" },
                } }
            end }"##,
            std::time::SystemTime::UNIX_EPOCH,
        )?;
        let Some(Node::Table(table)) = &component.tree else {
            panic!("{:?}", component.tree);
        };
        for (index, floor, share) in [
            (0, 5. * 0.62, 0.2),
            (1, 8. * 0.62, 1.),
            (2, 7. * 0.62 + 1., 0.2),
            (3, 0., 0.2),
        ] {
            let room = room(table, index);
            assert!((room.floor - floor).abs() < 0.01, "{index}: {room:?}");
            assert_eq!(room.share, share, "{index}");
        }
        Ok(())
    }
}
