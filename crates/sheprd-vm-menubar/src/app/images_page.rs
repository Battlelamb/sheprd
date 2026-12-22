//! The images new machines start from.

use super::{
    shell::{AppView, empty},
    theme::Palette,
    widgets::{Weight, button, icon, icon_button},
};
use gpui::{
    AnyElement, ClickEvent, Context, FontWeight, IntoElement, SharedString, div, prelude::*, px,
};
use sheprd_vm_menubar::{model::format_bytes, overview::system_name};

impl AppView {
    pub(crate) fn images_page(&self, colors: &Palette, cx: &mut Context<Self>) -> AnyElement {
        let images = &self.data.snapshot.images;
        if images.is_empty() {
            return empty(
                "No images yet. Set a machine up the way you like it, shut it down, then save it as an image from its page.",
                colors,
            )
            .max_w(px(520.))
            .into_any_element();
        }
        div()
            .child(
                div()
                    .pb(px(6.))
                    .text_color(colors.sub)
                    .child("Machines are copied from these. A copy takes seconds and only uses space for what changes."),
            )
            .children(images.iter().map(|image| {
                let name = image.name.clone();
                let id = |what: &str| SharedString::from(format!("{what}-image-{name}"));
                let row = div()
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .py(px(10.))
                    .border_b_1()
                    .border_color(colors.line)
                    .child(icon("icons/library.svg", colors.sub))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(
                                div()
                                    .truncate()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(name.clone()),
                            )
                            .child(
                                div()
                                    .text_size(px(12.))
                                    .text_color(colors.sub)
                                    .child(system_name(image.guest_os)),
                            ),
                    )
                    .child(
                        div()
                            .flex_none()
                            .text_color(colors.sub)
                            .child(format_bytes(image.disk_bytes)),
                    );
                if let Some(pending) = self.pending(&format!("image/{name}")) {
                    return row.child(button(
                        id("busy"),
                        None,
                        pending.label,
                        Weight::Plain,
                        false,
                        colors,
                    ));
                }
                let (new, rename, delete) = (name.clone(), name.clone(), name.clone());
                row.child(
                    button(id("new"), None, "New machine", Weight::Plain, true, colors).on_click(
                        cx.listener(move |view, _: &ClickEvent, window, cx| {
                            view.ask_new_machine(Some(new.clone()), window, cx);
                        }),
                    ),
                )
                .child(
                    icon_button(
                        id("rename"),
                        "icons/pencil.svg",
                        "Rename",
                        Weight::Plain,
                        colors,
                    )
                    .on_click(cx.listener(
                        move |view, _: &ClickEvent, window, cx| {
                            view.ask_rename_image(rename.clone(), window, cx);
                        },
                    )),
                )
                .child(
                    icon_button(
                        id("delete"),
                        "icons/trash.svg",
                        "Delete",
                        Weight::Danger,
                        colors,
                    )
                    .on_click(cx.listener(
                        move |view, _: &ClickEvent, window, cx| {
                            view.ask_delete_image(delete.clone(), window, cx);
                        },
                    )),
                )
            }))
            .into_any_element()
    }
}
