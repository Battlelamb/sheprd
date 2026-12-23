//! The machine being installed, over the Overview and in the sidebar.

use super::{
    shell::AppView,
    theme::Palette,
    widgets::{Weight, button, icon},
};
use gpui::{ClickEvent, Context, Div, FontWeight, div, prelude::*, px, relative};
use sheprd_machine_broker_client::protocol::InstallPhase;
use sheprd_vm_menubar::model::{
    MenuAction,
    install::{progress, share},
};

impl AppView {
    /// How the install goes, with a way to stop it, or why it failed.
    pub(crate) fn install_notice(&self, colors: &Palette, cx: &mut Context<Self>) -> Option<Div> {
        let install = self.data.snapshot.install.as_ref()?;
        let name = install.machine.clone();
        let failed = matches!(install.phase, InstallPhase::Failed { .. });
        let title = if failed {
            format!("{name} could not be installed")
        } else {
            format!("Installing {name}")
        };
        let busy = self.pending("").is_some();
        let again = MenuAction::InstallMachine {
            macos: install.is_macos(),
            name,
        };
        Some(
            div()
                .flex()
                .items_center()
                .gap(px(12.))
                .mb(px(16.))
                .px(px(12.))
                .py(px(10.))
                .rounded(px(9.))
                .bg(colors.side)
                .child(icon(
                    "icons/download.svg",
                    if failed { colors.danger } else { colors.sub },
                ))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .child(div().font_weight(FontWeight::SEMIBOLD).child(title))
                        .child(
                            div()
                                .text_size(px(12.))
                                .text_color(colors.sub)
                                .child(sentence(&progress(install))),
                        )
                        .children(share(install).map(|share| {
                            div()
                                .mt(px(6.))
                                .h(px(5.))
                                .w_full()
                                .rounded_full()
                                .bg(colors.selected)
                                .child(
                                    div()
                                        .h_full()
                                        .w(relative(share))
                                        .rounded_full()
                                        .bg(colors.running),
                                )
                        })),
                )
                .when(failed, |notice| {
                    notice.child(
                        button(
                            "install-again",
                            None,
                            "Try again",
                            Weight::Plain,
                            !busy,
                            colors,
                        )
                        .when(!busy, |button| {
                            button.on_click(cx.listener(move |view, _: &ClickEvent, _, cx| {
                                view.act(again.clone(), cx);
                            }))
                        }),
                    )
                })
                .child(
                    button(
                        "install-cancel",
                        None,
                        if failed { "Dismiss" } else { "Stop" },
                        Weight::Plain,
                        !busy,
                        colors,
                    )
                    .when(!busy, |button| {
                        button.on_click(cx.listener(|view, _: &ClickEvent, _, cx| {
                            view.act(MenuAction::CancelInstall, cx);
                        }))
                    }),
                ),
        )
    }
}

/// `text` with a capital, as it stands alone here.
fn sentence(text: &str) -> String {
    let mut letters = text.chars();
    letters.next().map_or_else(String::new, |first| {
        first.to_uppercase().chain(letters).collect()
    })
}
