//! Share now: this computer's relays, with their listen tokens, go to
//! every fleet host it may reach and every machine a window reaches
//! (`relay_sharing`), and the row says how far that got.
// i18n: migrated

use super::super::{SettingsWindow, ui};
use crate::{
    i18n::fl,
    relay_sharing::{Progress, RelaySharing},
};
use gpui::{Context, prelude::*};

/// The row's description for `progress`.
pub(in crate::settings_window) fn share_line(progress: Progress) -> String {
    let Progress {
        machines,
        took,
        running,
    } = progress;
    if machines == 0 {
        fl!("settings-remote-relay-share-none")
    } else if running > 0 {
        fl!(
            "settings-remote-relay-share-running",
            running = running,
            machines = machines
        )
    } else {
        fl!(
            "settings-remote-relay-share-took",
            took = took,
            machines = machines
        )
    }
}

impl SettingsWindow {
    /// Follows the sharing while the page shows, so the row moves as each
    /// machine answers.
    pub(in crate::settings_window) fn watch_relay_sharing(&mut self, cx: &mut Context<Self>) {
        if self.remote.sharing.is_none() {
            self.remote.sharing = Some(cx.observe_global::<RelaySharing>(|_, cx| cx.notify()));
        }
    }

    pub(super) fn relay_share_row(&self, cx: &mut Context<Self>) -> ui::Row {
        let theme = &self.theme;
        let progress = RelaySharing::progress(cx);
        let enabled = progress.machines > 0 && progress.running == 0;
        let button = ui::button(
            theme,
            "remote-relay-share-button",
            fl!("settings-remote-relay-share-button"),
            enabled,
        )
        .when(enabled, |button| {
            button.on_click(cx.listener(|_, _, _, cx| {
                RelaySharing::share_now(cx);
                cx.notify();
            }))
        });
        ui::row(
            theme,
            "remote-relay-share",
            fl!("settings-remote-relay-share"),
        )
        .description(share_line(progress))
        .control(button)
    }

    /// Computers that left the fleet holding a listen token: only changing
    /// the relay's token shuts them out, so the page says so until the user
    /// dismisses it.
    pub(super) fn relay_departed_row(&self, cx: &mut Context<Self>) -> Option<ui::Row> {
        let departed = RelaySharing::departed(cx);
        if departed.is_empty() {
            return None;
        }
        let theme = &self.theme;
        let names = departed
            .iter()
            .map(|name| crate::notifications::safe_text(name, 64))
            .collect::<Vec<_>>()
            .join(", ");
        let dismiss = ui::button(
            theme,
            "remote-relay-departed-dismiss",
            fl!("settings-remote-relay-departed-dismiss"),
            true,
        )
        .on_click(cx.listener(|_, _, _, cx| {
            RelaySharing::dismiss_departed(cx);
            cx.notify();
        }));
        Some(
            ui::row(
                theme,
                "remote-relay-departed",
                fl!("settings-remote-relay-departed"),
            )
            .dot(theme.ink(theme.palette[3]))
            .description(fl!(
                "settings-remote-relay-departed-note",
                computers = names,
                count = departed.len()
            ))
            .control(dismiss),
        )
    }
}
