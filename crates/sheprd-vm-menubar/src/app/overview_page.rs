//! Overview: the machines in use now, and who used them today.

use super::{
    shell::{AppView, Page, empty},
    theme::{CARD_RADIUS, Palette},
    widgets::{icon, machine_chip, place_line, section, segments, state_dot, tip, who_chip},
};
use gpui::{
    AnyElement, ClickEvent, Context, Div, FontWeight, IntoElement, ObjectFit, Role, SharedString,
    Stateful, div, img, prelude::*, px, relative,
};
use sheprd_vm_menubar::overview::{
    self, Driving, MachineView, Slot,
    timeline::{Bar, GroupBy, Lane, Range, lanes},
};

const LANE_LABEL: gpui::Pixels = px(142.);
const LANE_GAP: gpui::Pixels = px(16.);
const ROW: f32 = 40.;

impl AppView {
    pub(crate) fn overview_page(&self, colors: &Palette, cx: &mut Context<Self>) -> AnyElement {
        if !self.data.snapshot.connected {
            return empty(
                self.data
                    .snapshot
                    .last_error
                    .clone()
                    .unwrap_or_else(|| "Connecting to your machines…".to_owned()),
                colors,
            )
            .into_any_element();
        }
        div()
            .children(self.outdated_notice(colors, cx))
            .children(self.install_notice(colors, cx))
            .child(section("In use now"))
            .child(
                div().flex().flex_wrap().gap(px(14.)).pt(px(8.)).children(
                    overview::slots(&self.data.snapshot)
                        .iter()
                        .map(|slot| self.slot(slot, colors, cx)),
                ),
            )
            .child(self.today(colors, cx))
            .into_any_element()
    }

    fn slot(&self, slot: &Slot, colors: &Palette, cx: &mut Context<Self>) -> AnyElement {
        let frame = div()
            .flex_1()
            .min_w(px(330.))
            .min_h(px(142.))
            .rounded(CARD_RADIUS);
        let vacant = |title: &'static str, detail: &'static str| {
            div()
                .flex()
                .flex_col()
                .flex_1()
                .items_center()
                .justify_center()
                .min_w(px(330.))
                .min_h(px(142.))
                .rounded(CARD_RADIUS)
                .border_1()
                .border_dashed()
                .border_color(colors.line)
                .text_color(colors.sub)
                .child(title)
                .child(
                    div()
                        .text_size(px(12.))
                        .text_color(colors.faint)
                        .child(detail),
                )
                .into_any_element()
        };
        match slot {
            Slot::Free => vacant("Free slot", "Start a machine to use it."),
            Slot::Elsewhere => vacant("In use by another app", "Such as Tart or UTM."),
            Slot::Machine(machine) => frame
                .flex()
                .gap(px(13.))
                .p(px(11.))
                .bg(colors.side)
                .child(
                    div().flex_1().min_w_0().child(
                        self.open_machine(
                            SharedString::from(format!("screen-{}", machine.name)),
                            &machine.name,
                            cx,
                        )
                        .tooltip(tip(format!("Open {}", machine.name)))
                        .child(self.picture(machine, colors)),
                    ),
                )
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .flex_1()
                        .min_w_0()
                        .gap(px(5.))
                        .child(
                            div()
                                .truncate()
                                .text_size(px(14.))
                                .font_weight(FontWeight::SEMIBOLD)
                                .child(machine.name.clone()),
                        )
                        .child(machine_chip(machine, colors))
                        .children(machine.who.as_ref().and_then(|who| place_line(who, colors)))
                        .children(machine.detail().map(|detail| {
                            div()
                                .line_clamp(2)
                                .text_size(px(12.))
                                .text_color(colors.sub)
                                .child(detail)
                        }))
                        .child(div().flex_1())
                        .child(
                            div()
                                .flex()
                                .children(self.primary_button(machine, colors, cx)),
                        ),
                )
                .into_any_element(),
        }
    }

    /// Something that opens `machine`’s page.
    pub(crate) fn open_machine(
        &self,
        id: SharedString,
        machine: &str,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let page = Page::Machine(machine.to_owned());
        div()
            .id(id)
            .role(Role::Button)
            .aria_label(format!("Open {machine}"))
            .cursor_pointer()
            .on_click(cx.listener(move |view, _: &ClickEvent, _, cx| view.open(page.clone(), cx)))
    }

    /// The machine's screen, framed in the color of whoever drives it.
    pub(crate) fn picture(&self, machine: &MachineView, colors: &Palette) -> Div {
        let driving = machine.driving();
        let frame = div()
            .relative()
            .w_full()
            .aspect_ratio(1.6)
            .rounded(px(8.))
            .overflow_hidden()
            .bg(colors.selected)
            .border_2()
            .border_color(if driving == Driving::Nobody {
                colors.line
            } else {
                colors.driving(driving).0
            });
        match self.screens.image(&machine.name) {
            Some(image) => frame.child(img(image).size_full().object_fit(ObjectFit::Cover)),
            None => frame
                .flex()
                .items_center()
                .justify_center()
                .text_size(px(12.))
                .text_color(colors.sub)
                .child(
                    if matches!(self.page, Page::Machine(_)) && machine.is_running() {
                        "Connecting…"
                    } else if machine.is_running() {
                        "Open it to see its screen"
                    } else {
                        machine.state_label()
                    },
                ),
        }
    }

    fn today(&self, colors: &Palette, cx: &mut Context<Self>) -> impl IntoElement {
        let view = cx.entity().downgrade();
        let turns = self
            .data
            .history
            .as_ref()
            .map_or(&[][..], |history| &history.turns);
        let range = Range::today(turns, &self.clock, self.data.now_ms);
        let title = div()
            .flex()
            .items_center()
            .pt(px(22.))
            .pb(px(4.))
            .child(section(range.title(&self.clock)).flex_1())
            .child(segments(
                "group-by",
                &[
                    (GroupBy::Machine, "By machine"),
                    (GroupBy::Project, "By project"),
                ],
                self.group_by,
                colors,
                move |by, _, cx| {
                    let _ = view.update(cx, |view, cx| {
                        view.group_by = by;
                        cx.notify();
                    });
                },
            ));
        let Some(history) = &self.data.history else {
            return div()
                .child(title)
                .child(empty("Reading today’s history…", colors));
        };
        if let Some(problem) = &history.problem {
            return div().child(title).child(empty(
                format!("Sheprd VM can’t keep history right now: {problem}"),
                colors,
            ));
        }
        let lanes = lanes(
            &history.turns,
            &self.data.snapshot.machines,
            range,
            self.group_by,
        );
        if lanes.is_empty() {
            return div()
                .child(title)
                .child(empty("Nobody has used a machine yet.", colors));
        }
        let selected = self.selected_bar.and_then(|id| {
            lanes
                .iter()
                .flat_map(|lane| &lane.bars)
                .find(|bar| bar.id == id)
        });
        let any = lanes.iter().any(|lane| !lane.bars.is_empty());
        let details = match selected {
            Some(bar) => self.bar_details(bar, colors).into_any_element(),
            None if !any => empty("Nobody has used a machine yet.", colors).into_any_element(),
            None => div()
                .pt(px(12.))
                .text_size(px(12.))
                .text_color(colors.faint)
                .child("Click a bar to see what happened.")
                .into_any_element(),
        };
        div()
            .child(title)
            .child(self.axis(range, colors))
            .children(
                lanes
                    .iter()
                    .enumerate()
                    .map(|(index, lane)| self.lane(index, lane, colors, cx)),
            )
            .child(details)
    }

    fn axis(&self, range: Range, colors: &Palette) -> impl IntoElement {
        div()
            .flex()
            .gap(LANE_GAP)
            .py(px(4.))
            .text_size(px(12.))
            .text_color(colors.faint)
            .child(div().flex_none().w(LANE_LABEL))
            .child(
                div()
                    .relative()
                    .flex_1()
                    .h(px(18.))
                    .children(
                        range.ticks(&self.clock).into_iter().map(|(share, label)| {
                            div().absolute().left(relative(share)).child(label)
                        }),
                    )
                    .child(div().absolute().right_0().child("Now")),
            )
    }

    fn lane(&self, index: usize, lane: &Lane, colors: &Palette, cx: &mut Context<Self>) -> Div {
        let machine = lane.machine.as_deref().and_then(|name| self.machine(name));
        let title = div()
            .truncate()
            .font_weight(FontWeight::SEMIBOLD)
            .child(lane.title.clone());
        let title = match &machine {
            Some(machine) => self
                .open_machine(
                    SharedString::from(format!("lane-{}", machine.name)),
                    &machine.name,
                    cx,
                )
                .flex()
                .items_center()
                .gap(px(8.))
                .child(state_dot(machine, colors))
                .child(title)
                .into_any_element(),
            None => title.into_any_element(),
        };
        let subtitle = lane
            .subtitle
            .clone()
            .or_else(|| machine.map(|machine| machine.system.to_owned()));
        div()
            .flex()
            .gap(LANE_GAP)
            .py(px(7.))
            .border_b_1()
            .border_color(colors.line)
            .child(
                div()
                    .flex_none()
                    .w(LANE_LABEL)
                    .child(title)
                    .children(subtitle.map(|subtitle| {
                        div()
                            .truncate()
                            .text_size(px(12.))
                            .text_color(colors.sub)
                            .child(subtitle)
                    })),
            )
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_w_0()
                    .h(px(ROW * lane.rows as f32))
                    .children(lane.bars.iter().map(|bar| self.bar(index, bar, colors, cx))),
            )
    }

    /// Whose color a bar takes: amber while its agent waits for the person.
    fn bar_driving(&self, bar: &Bar) -> Driving {
        let now = bar
            .ended_ms
            .is_none()
            .then(|| self.machine(&bar.machine))
            .flatten();
        match now {
            Some(machine) if machine.driving() == Driving::NeedsYou => Driving::NeedsYou,
            _ => bar.who.kind,
        }
    }

    fn bar(
        &self,
        lane: usize,
        bar: &Bar,
        colors: &Palette,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let (ink, wash) = colors.driving(self.bar_driving(bar));
        let id = bar.id;
        let on = self.selected_bar == Some(id);
        // By machine a bar says who; by project it says where.
        let (first, second) = match self.group_by {
            GroupBy::Machine => (bar.who.name.clone(), bar.who.place_label()),
            GroupBy::Project => (
                bar.machine.clone(),
                (bar.who.kind != Driving::You).then(|| bar.who.name.clone()),
            ),
        };
        let described = format!(
            "{} on {}, {}",
            bar.who.described(),
            bar.machine,
            bar.times(&self.clock)
        );
        div()
            .id(SharedString::from(format!("bar-{lane}-{id}")))
            .role(Role::Button)
            .aria_label(described.clone())
            .aria_selected(on)
            .tab_index(0)
            .absolute()
            .left(relative(bar.left))
            .w(relative(bar.width))
            .top(px(ROW * bar.row as f32 + 1.))
            .h(px(ROW - 3.))
            .flex()
            .items_center()
            .gap(px(6.))
            .overflow_hidden()
            .rounded(px(6.))
            .border_1()
            .border_color(if on { ink } else { wash })
            .focus_visible(move |style| style.border_color(ink))
            .bg(wash)
            .text_color(ink)
            .text_size(px(12.))
            .cursor_pointer()
            .tooltip(tip(described))
            // Too narrow for words: the color, and the tooltip, tell.
            .when(bar.width >= 0.05, |bar_view| {
                bar_view
                    .px(px(8.))
                    .child(icon(bar.who.icon, ink).size(px(13.)))
            })
            .when(bar.width >= 0.1, |bar_view| {
                bar_view.child(
                    div()
                        .min_w_0()
                        .line_height(px(15.))
                        .child(
                            div()
                                .truncate()
                                .font_weight(FontWeight::MEDIUM)
                                .child(first),
                        )
                        .children(
                            second.map(|second| div().truncate().text_size(px(11.)).child(second)),
                        ),
                )
            })
            .on_click(cx.listener(move |view, _: &ClickEvent, _, cx| {
                view.selected_bar = (view.selected_bar != Some(id)).then_some(id);
                cx.notify();
            }))
    }

    fn bar_details(&self, bar: &Bar, colors: &Palette) -> impl IntoElement {
        let driving = self.bar_driving(bar);
        let need = (driving == Driving::NeedsYou)
            .then(|| self.machine(&bar.machine).and_then(|machine| machine.need))
            .flatten();
        div()
            .flex()
            .items_center()
            .gap(px(12.))
            .mt(px(12.))
            .px(px(12.))
            .py(px(10.))
            .rounded(px(9.))
            .bg(colors.side)
            .child(div().flex_none().child(who_chip(
                driving,
                bar.who.icon,
                bar.who.name.clone(),
                colors,
            )))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .children(place_line(&bar.who, colors))
                    .child(
                        div()
                            .truncate()
                            .text_size(px(12.))
                            .text_color(colors.sub)
                            .child(need.unwrap_or_else(|| bar.summary())),
                    ),
            )
            .child(
                div()
                    .flex_none()
                    .text_size(px(12.))
                    .text_color(colors.sub)
                    .child(format!("{}, {}", bar.machine, bar.times(&self.clock))),
            )
    }
}
