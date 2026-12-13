//! The app menu's update actions, wherever the focus is: checking for an
//! update of this app, updating Sheprd everywhere, setting up every host,
//! and the update window's previews.

use crate::{
    CheckForUpdates, SetUpAllHosts, SheprdWindow, ShowUpdatePreview, UpdateAllSheprd,
    actions::{ShowUpdateDownloadPreview, ShowUpdateHomebrewPreview},
};
use gpui::{Context, InteractiveElement};

pub(super) fn register<E: InteractiveElement>(element: E, cx: &mut Context<SheprdWindow>) -> E {
    element
        .on_action(cx.listener(|this, _: &CheckForUpdates, window, cx| {
            this.open_app_update(false, window, cx);
            this.updater.check();
        }))
        .on_action(cx.listener(|this, _: &UpdateAllSheprd, window, cx| {
            this.ask_remote_update_all(crate::remote_update::Scope::Everywhere, window, cx);
        }))
        .on_action(cx.listener(|this, _: &SetUpAllHosts, window, cx| {
            this.open_host_setup(window, cx);
        }))
        .on_action(cx.listener(|this, _: &ShowUpdatePreview, window, cx| {
            this.open_app_update(true, window, cx);
        }))
        .on_action(
            cx.listener(|this, _: &ShowUpdateDownloadPreview, window, cx| {
                this.show_updates(
                    Some(crate::updater::State::Downloading {
                        received: 50_000_000,
                        total: 100_000_000,
                    }),
                    window,
                    cx,
                );
            }),
        )
        .on_action(
            cx.listener(|this, _: &ShowUpdateHomebrewPreview, window, cx| {
                this.show_updates(
                    Some(crate::updater::State::Upgrading {
                        detail: crate::updater::Progress::Refreshing,
                    }),
                    window,
                    cx,
                );
            }),
        )
}
