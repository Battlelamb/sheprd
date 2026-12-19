//! Settings > Vault (`docs/mobile-secret-vault-plan.md`, Desktop vault):
//! the lock and its window, the secrets without their values, an inline
//! form to add or edit one, and how the vault syncs and unlocks. Every
//! action runs on [`DesktopVault`]'s workers; the page only draws.
// i18n: migrated

use super::{SettingsWindow, ui};
use crate::{
    i18n::fl,
    settings_window::Section,
    vault::{Busy, DesktopVault},
};
use gpui::{prelude::*, *};
use sheprd_credentials::vault::UnlockDuration;
use std::time::{Duration, Instant};

mod entries;
mod form;
mod sync;

/// The page's state while it shows.
#[derive(Default)]
pub(in crate::settings_window) struct VaultPage {
    form: Option<form::Form>,
    /// The entry whose Delete waits for confirmation.
    deleting: Option<String>,
    /// The entry `sheprd secret open NAME` named.
    focus: Option<String>,
    /// A redraw is due in a second, for a countdown.
    ticking: bool,
}

/// Opens Settings at Vault, `entry_name` highlighted when given. The
/// control handler for `sheprd secret open [NAME]` calls it.
// Unused until the control handler lands in a parallel change.
#[allow(dead_code)]
pub(crate) fn open(
    source: WeakEntity<crate::SheprdWindow>,
    entry_name: Option<String>,
    cx: &mut App,
) {
    crate::settings_window::open(source, cx);
    crate::settings_window::open::once_open(
        move |view, window, cx| {
            view.select_section(Section::Vault, window, cx);
            view.vault.focus = entry_name;
            cx.notify();
        },
        cx,
    );
}

/// `m:ss` for a countdown.
fn clock(seconds: u64) -> String {
    format!("{}:{:02}", seconds / 60, seconds % 60)
}

/// A small badge beside an entry.
fn pill(theme: &crate::config::Theme, id: String, text: String) -> Div {
    div()
        .debug_selector(move || id.clone())
        .flex_none()
        .px(px(6.))
        .py(px(1.))
        .rounded(px(4.))
        .bg(rgb(theme.active))
        .text_size(px(10.5))
        .text_color(rgb(theme.subtext()))
        .child(text)
}

impl SettingsWindow {
    /// The page shows: install the vault and read its list.
    pub(in crate::settings_window) fn open_vault_page(&mut self, cx: &mut Context<Self>) {
        DesktopVault::ensure(cx);
        DesktopVault::refresh(cx);
        DesktopVault::read_sync_source(cx);
    }

    /// The page went away: forget the form and any pending Delete. A
    /// revealed value still hides on its own timer.
    pub(in crate::settings_window) fn close_vault_page(&mut self) {
        let ticking = self.vault.ticking;
        self.vault = VaultPage {
            ticking,
            ..VaultPage::default()
        };
    }

    /// Redraws in a second while a countdown shows.
    fn vault_tick(&mut self, cx: &mut Context<Self>) {
        if self.vault.ticking {
            return;
        }
        self.vault.ticking = true;
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_secs(1)).await;
            let _ = this.update(cx, |this, cx| {
                this.vault.ticking = false;
                cx.notify();
            });
        })
        .detach();
    }

    pub(in crate::settings_window) fn render_vault(&mut self, cx: &mut Context<Self>) -> Div {
        let now = Instant::now();
        let theme = self.theme.clone();
        let mut page = div().flex().flex_col();
        let (unlocked, revealing, error, notice) = match DesktopVault::get(cx) {
            Some(vault) => (
                vault.is_unlocked(now),
                vault.snapshot().is_some_and(|snapshot| {
                    snapshot
                        .entries
                        .iter()
                        .any(|entry| vault.revealed(&entry.name, now).is_some())
                }),
                vault.error().map(str::to_owned),
                vault.notice().map(str::to_owned),
            ),
            None => (false, false, None, None),
        };
        if unlocked || revealing {
            self.vault_tick(cx);
        }
        if let Some(error) = error {
            page = page.child(
                ui::card(&theme).mt(px(8.)).child(
                    ui::row(&theme, "vault-error", fl!("settings-vault-failed"))
                        .description(crate::notifications::safe_text(&error, 300))
                        .dot(theme.ink(theme.palette[1]))
                        .last(),
                ),
            );
        }
        if let Some(notice) = notice {
            page = page.child(
                ui::card(&theme).mt(px(8.)).child(
                    ui::row(&theme, "vault-notice", notice)
                        .dot(theme.ink(theme.palette[2]))
                        .last(),
                ),
            );
        }
        page.child(ui::rows_card(&theme, self.vault_status_rows(now, cx)).mt(px(8.)))
            .children(self.render_vault_form(cx))
            .child(self.render_vault_entries(now, cx))
            .child(ui::rows_card(&theme, self.vault_sync_rows(cx)).mt(px(8.)))
    }

    /// The lock, its window, and Sheprd's waiting credentials.
    fn vault_status_rows(&self, now: Instant, cx: &mut Context<Self>) -> Vec<ui::Row> {
        let theme = &self.theme;
        let Some(vault) = DesktopVault::get(cx) else {
            return vec![
                ui::row(theme, "vault-status", fl!("settings-vault-locked"))
                    .description(fl!("settings-vault-reading"))
                    .last(),
            ];
        };
        if !vault.available() {
            return vec![
                ui::row(theme, "vault-status", fl!("settings-vault-unavailable"))
                    .description(fl!("settings-vault-unavailable-description"))
                    .last(),
            ];
        }
        let busy = vault.busy();
        let idle = busy.is_none();
        let pending = vault
            .snapshot()
            .map(|snapshot| snapshot.pending.clone())
            .unwrap_or_default();
        let mut row = match vault.remaining_secs(now).filter(|_| vault.is_unlocked(now)) {
            Some(left) => {
                let lock = ui::button(
                    theme,
                    "vault-lock-now",
                    fl!("settings-vault-lock-now", time = clock(left)),
                    true,
                )
                .on_click(cx.listener(|_, _, _, cx| DesktopVault::lock_now(cx)));
                ui::row(theme, "vault-status", fl!("settings-vault-unlocked"))
                    .description(fl!(
                        "settings-vault-unlocked-description",
                        time = clock(left)
                    ))
                    .dot(theme.ink(theme.palette[2]))
                    .control(lock)
            }
            None => {
                let description = if vault.reading() {
                    fl!("settings-vault-reading")
                } else {
                    fl!("settings-vault-locked-description")
                };
                let once = if busy == Some(Busy::Unlocking) {
                    fl!("settings-vault-unlocking")
                } else {
                    fl!("settings-vault-unlock-once")
                };
                ui::row(theme, "vault-status", fl!("settings-vault-locked"))
                    .description(description)
                    .control(
                        ui::button(theme, "vault-unlock-once", once, idle).when(idle, |b| {
                            b.on_click(cx.listener(|_, _, _, cx| {
                                DesktopVault::unlock(cx, UnlockDuration::JustOnce);
                            }))
                        }),
                    )
                    .control(
                        ui::primary_button(
                            theme,
                            "vault-unlock-window",
                            fl!("settings-vault-unlock-window"),
                            idle,
                        )
                        .when(idle, |b| {
                            b.on_click(cx.listener(|_, _, _, cx| {
                                DesktopVault::unlock(cx, UnlockDuration::TenMinutes);
                            }))
                        }),
                    )
            }
        };
        if pending.is_empty() {
            row = row.last();
            return vec![row];
        }
        let absorb = ui::button(
            theme,
            "vault-absorb",
            if busy == Some(Busy::Absorbing) {
                fl!("settings-vault-working")
            } else {
                fl!("settings-vault-absorb", count = pending.len())
            },
            idle,
        )
        .when(idle, |b| {
            b.on_click(cx.listener(|_, _, _, cx| {
                DesktopVault::absorb(cx);
            }))
        });
        vec![
            row,
            ui::row(
                theme,
                "vault-pending",
                fl!("settings-vault-pending", count = pending.len()),
            )
            .description(fl!(
                "settings-vault-pending-description",
                names = pending.join(", ")
            ))
            .dot(theme.ink(theme.palette[3]))
            .control(absorb)
            .last(),
        ]
    }
}
