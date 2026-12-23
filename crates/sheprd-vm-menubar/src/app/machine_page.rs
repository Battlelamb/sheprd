//! One machine: its live screen, who has it, and what it is.

use super::{
    shell::{AppView, empty},
    theme::Palette,
    widgets::{Weight, button, icon, machine_chip, place_line, section, tip},
};
use gpui::{
    AnyElement, App, ClickEvent, Context, Div, FontWeight, IntoElement, NativeView, Window, div,
    prelude::*, px,
};
use sheprd_vm_menubar::{
    guest_view::GuestView,
    model::{MenuAction, format_bytes},
    overview::{Driving, MachineView},
    viewer::HumanLeases,
};

/// A machine's screen embedded in the window. The handle to it goes first,
/// so the window lets go of the view before its stream stops.
pub(crate) struct LiveScreen {
    native: NativeView,
    guest: GuestView,
}

impl LiveScreen {
    pub(crate) fn open(
        machine: &str,
        leases: HumanLeases,
        broker: std::path::PathBuf,
        window: &mut Window,
        cx: &mut App,
    ) -> Option<Self> {
        let guest = GuestView::open(machine, leases, broker)?;
        // SAFETY: the pointer is to a live NSView in no view hierarchy, which
        // `guest` keeps alive for longer than the window's handle to it.
        #[allow(unsafe_code)]
        let native = unsafe { NativeView::new(guest.as_ptr(), window, cx) };
        match native {
            Ok(native) => Some(Self { native, guest }),
            Err(error) => {
                tracing::warn!(%error, "Could not embed the machine's screen");
                None
            }
        }
    }

    pub(crate) fn machine(&self) -> &str {
        self.guest.machine()
    }

    /// See [`GuestView::keep_up`].
    pub(crate) fn keep_up(&self) {
        self.guest.keep_up();
    }

    pub(crate) fn status(&self) -> Option<&'static str> {
        self.guest.status()
    }

    pub(crate) fn guest_size(&self) -> Option<(u32, u32)> {
        self.guest.guest_size()
    }
}

impl AppView {
    pub(crate) fn machine_page(
        &self,
        name: &str,
        colors: &Palette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Some(machine) = self.machine(name) else {
            return empty("This machine no longer exists.", colors).into_any_element();
        };
        div()
            .flex()
            .flex_col()
            .gap(px(16.))
            .children(need_notice(&machine, colors))
            .child(
                div()
                    .flex()
                    .gap(px(20.))
                    .items_start()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap(px(18.))
                            .child(self.screen(&machine, colors))
                            .child(self.recent_activity(&machine, colors)),
                    )
                    .child(self.machine_aside(&machine, colors, cx)),
            )
            .into_any_element()
    }

    /// The live screen when it runs, the last picture or a word otherwise.
    fn screen(&self, machine: &MachineView, colors: &Palette) -> Div {
        let Some(live) = self
            .live
            .as_ref()
            .filter(|live| machine.is_running() && live.machine() == machine.name)
        else {
            return self.picture(machine, colors);
        };
        let driving = machine.driving();
        let (width, height) = live.guest_size().unwrap_or((16, 10));
        div()
            .relative()
            .w_full()
            .p(px(3.))
            .rounded(px(5.))
            .bg(if driving == Driving::Nobody {
                colors.line
            } else {
                colors.driving(driving).0
            })
            .child(
                div()
                    .w_full()
                    .aspect_ratio(width as f32 / height.max(1) as f32)
                    .child(live.native.clone()),
            )
            .children(live.status().map(|status| {
                div()
                    .absolute()
                    .left(px(12.))
                    .bottom(px(12.))
                    .max_w(gpui::relative(0.9))
                    .px(px(9.))
                    .py(px(4.))
                    .rounded(px(6.))
                    .bg(colors.ink)
                    .text_color(colors.window)
                    .text_size(px(12.))
                    .child(status)
            }))
    }

    fn machine_aside(
        &self,
        machine: &MachineView,
        colors: &Palette,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        div()
            .flex()
            .flex_col()
            .flex_none()
            .w(px(256.))
            .gap(px(16.))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(7.))
                    .child(section("In use by"))
                    .child(machine_chip(machine, colors))
                    .children(machine.who.as_ref().and_then(|who| place_line(who, colors)))
                    .children(
                        machine
                            .detail()
                            .filter(|_| machine.need.is_none())
                            .map(|detail| {
                                div()
                                    .text_size(px(12.))
                                    .text_color(colors.sub)
                                    .child(detail)
                            }),
                    ),
            )
            .child(facts(machine, colors))
            .child(self.manage(machine, colors, cx))
    }

    /// What the person can do to the machine itself.
    fn manage(&self, machine: &MachineView, colors: &Palette, cx: &mut Context<Self>) -> Div {
        let name = machine.name.clone();
        let busy = self.pending(&name).is_some();
        // Its disk must be whole, without a state saved beside it.
        let why_not = if machine.is_live() {
            Some("Shut it down first")
        } else if machine.saved {
            Some("It is suspended. Resume it, then shut it down first")
        } else {
            None
        };
        type Ask = fn(&mut AppView, String, &mut Window, &mut Context<AppView>);
        let mut asks: Vec<(&'static str, &'static str, &'static str, Option<&str>, Ask)> = vec![
            (
                "save-image",
                "icons/library.svg",
                "Save as image",
                why_not,
                AppView::ask_save_image,
            ),
            (
                "duplicate",
                "icons/fan-out.svg",
                "Duplicate",
                why_not,
                AppView::ask_duplicate,
            ),
        ];
        if !machine.temporary {
            asks.push((
                "rename",
                "icons/pencil.svg",
                "Rename",
                why_not,
                AppView::ask_rename_machine,
            ));
        }
        if machine.is_live() {
            asks.push((
                "force-off",
                "icons/plug.svg",
                "Force power off",
                None,
                AppView::ask_force_off,
            ));
        }
        asks.push((
            "delete",
            "icons/trash.svg",
            "Delete",
            machine.is_live().then_some("Shut it down first"),
            AppView::ask_delete_machine,
        ));
        div()
            .flex()
            .flex_col()
            .items_start()
            .gap(px(7.))
            .when(machine.temporary, |list| {
                let name = name.clone();
                list.child(
                    button(
                        "keep-machine",
                        Some("icons/pin.svg"),
                        "Keep this machine",
                        Weight::Plain,
                        !busy,
                        colors,
                    )
                    .when(!busy, |button| {
                        button.on_click(cx.listener(move |view, _: &ClickEvent, _, cx| {
                            view.act(MenuAction::KeepVm(name.clone()), cx);
                        }))
                    }),
                )
            })
            .children(asks.into_iter().map(|(id, path, label, why_not, ask)| {
                let weight = if matches!(id, "delete" | "force-off") {
                    Weight::Danger
                } else {
                    Weight::Plain
                };
                let enabled = !busy && why_not.is_none();
                let name = name.clone();
                button(id, Some(path), label, weight, enabled, colors)
                    .when_some(why_not, |button, why| button.tooltip(tip(why.to_owned())))
                    .when(enabled, |button| {
                        button.on_click(cx.listener(move |view, _: &ClickEvent, window, cx| {
                            ask(view, name.clone(), window, cx);
                        }))
                    })
            }))
    }
}

/// What an agent asks of the person, over everything else on the page.
fn need_notice(machine: &MachineView, colors: &Palette) -> Option<impl IntoElement> {
    let need = machine.need.as_ref()?;
    let who = machine.who.as_ref()?;
    Some(
        div()
            .flex()
            .items_center()
            .gap(px(10.))
            .px(px(12.))
            .py(px(10.))
            .rounded(px(9.))
            .bg(colors.need_wash)
            .child(icon("icons/hand.svg", colors.need))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(div().font_weight(FontWeight::SEMIBOLD).child(need.clone()))
                    .child(
                        div()
                            .text_size(px(12.))
                            .text_color(colors.sub)
                            .child(format!(
                                "{} waits. Take over, do it, then hand the machine back.",
                                who.described()
                            )),
                    ),
            ),
    )
}

fn facts(machine: &MachineView, colors: &Palette) -> impl IntoElement {
    let rows = [
        ("System", Some(machine.system.to_owned())),
        ("State", Some(machine.state_label().to_owned())),
        ("Disk used", Some(format_bytes(machine.disk_bytes))),
        ("Made from", machine.source_image.clone()),
        (
            "When released",
            Some(if machine.temporary { "Deleted" } else { "Kept" }.to_owned()),
        ),
    ];
    div()
        .flex()
        .flex_col()
        .gap(px(5.))
        .text_size(px(12.5))
        .children(rows.into_iter().filter_map(|(label, value)| {
            Some(
                div()
                    .flex()
                    .gap(px(14.))
                    .child(
                        div()
                            .flex_none()
                            .w(px(96.))
                            .text_color(colors.sub)
                            .child(label),
                    )
                    .child(div().min_w_0().truncate().child(value?)),
            )
        }))
}

impl AppView {
    /// The last few things done on this machine.
    fn recent_activity(&self, machine: &MachineView, colors: &Palette) -> Div {
        div()
            .child(section("Recent activity"))
            .child(self.activity(Some(&machine.name), 5, colors))
    }
}
