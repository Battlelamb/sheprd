//! The vault's secrets: name, label, scope, sync and origin badges,
//! deliveries, and Reveal (hidden again after 30 seconds), Edit, Delete.
// i18n: migrated

use super::{SettingsWindow, form::Form, pill, ui};
use crate::{
    i18n::fl,
    vault::{Busy, DesktopVault, ScopeSummary, SyncBadge},
};
use gpui::{prelude::*, *};
use secrecy::ExposeSecret as _;
use sheprd_credentials::vault::{CredentialOrigin, Entry};
use std::time::Instant;

impl SettingsWindow {
    pub(super) fn render_vault_entries(&mut self, now: Instant, cx: &mut Context<Self>) -> Div {
        let theme = self.theme.clone();
        let (entries, computers, idle) = match DesktopVault::get(cx) {
            Some(vault) => (
                vault
                    .snapshot()
                    .map(|snapshot| snapshot.entries.clone())
                    .unwrap_or_default(),
                vault.computers(cx),
                vault.available() && vault.busy().is_none() && vault.snapshot().is_some(),
            ),
            None => (Vec::new(), Vec::new(), false),
        };
        let can_add = idle && self.vault.form.is_none();
        let add = ui::button(&theme, "vault-add", fl!("settings-vault-add"), can_add).when(
            can_add,
            |button| {
                button.on_click(cx.listener(|this, _, window, cx| {
                    this.vault.form = Some(Form::new(None, this, window, cx));
                    cx.notify();
                }))
            },
        );
        let mut rows = vec![
            ui::row(&theme, "vault-entries", fl!("settings-vault-entries"))
                .description(fl!(
                    "settings-vault-entries-description",
                    count = entries.len()
                ))
                .control(add),
        ];
        let computer = computers.first().cloned().unwrap_or_default();
        for (index, entry) in entries.iter().enumerate() {
            rows.push(self.vault_entry_row(index, entry, &computer, idle, now, cx));
        }
        if let Some(last) = rows.pop() {
            rows.push(last.last());
        }
        ui::rows_card(&theme, rows).mt(px(8.))
    }

    fn vault_entry_row(
        &self,
        index: usize,
        entry: &Entry,
        computer: &str,
        idle: bool,
        now: Instant,
        cx: &mut Context<Self>,
    ) -> ui::Row {
        let theme = &self.theme;
        let name = entry.name.clone();
        let mut details = Vec::new();
        if !entry.label.is_empty() {
            details.push(entry.label.clone());
        }
        details.push(scope_text(&ScopeSummary::of(&entry.scope, computer)));
        if !entry.deliveries.is_empty() {
            details.push(fl!(
                "settings-vault-deliveries",
                count = entry.deliveries.len()
            ));
        }
        let sync = match SyncBadge::of(&entry.sync) {
            SyncBadge::Synced => fl!("settings-vault-sync-synced"),
            SyncBadge::Leased(owner) => fl!("settings-vault-sync-leased", owner = owner),
            SyncBadge::Local => fl!("settings-vault-sync-local"),
        };
        let origin = match entry.origin {
            CredentialOrigin::Sheprd { .. } => fl!("settings-vault-origin-sheprd"),
            CredentialOrigin::User => fl!("settings-vault-origin-user"),
        };
        let vault = DesktopVault::get(cx);
        let revealed = vault.and_then(|vault| {
            vault
                .revealed(&name, now)
                .map(|(value, left)| (value.expose_secret().to_owned(), left))
        });
        let revealing = vault.is_some_and(|vault| vault.busy() == Some(Busy::Revealing));
        let focused = self.vault.focus.as_deref() == Some(name.as_str());
        let mut row = ui::row(theme, format!("vault-entry-{index}"), name.clone())
            .description(details.join(" · "))
            .control(pill(theme, format!("vault-entry-{index}-sync"), sync))
            .control(pill(theme, format!("vault-entry-{index}-origin"), origin));
        if focused {
            row = row.dot(theme.primary());
        }
        if self.vault.deleting.as_deref() == Some(name.as_str()) {
            let confirm_name = name.clone();
            return row
                .control(
                    ui::button(
                        theme,
                        format!("vault-entry-{index}-cancel"),
                        fl!("settings-vault-cancel"),
                        true,
                    )
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.vault.deleting = None;
                        cx.notify();
                    })),
                )
                .control(
                    ui::primary_button(
                        theme,
                        format!("vault-entry-{index}-confirm"),
                        fl!("settings-vault-delete-confirm", name = name),
                        idle,
                    )
                    .when(idle, |button| {
                        button.on_click(cx.listener(move |this, _, _, cx| {
                            this.vault.deleting = None;
                            DesktopVault::delete(cx, confirm_name.clone());
                            cx.notify();
                        }))
                    }),
                );
        }
        row = match revealed {
            Some((value, left)) => row
                .control(
                    div()
                        .debug_selector(move || format!("vault-entry-{index}-value"))
                        .max_w(px(220.))
                        .truncate()
                        .px(px(6.))
                        .py(px(2.))
                        .rounded(px(4.))
                        .bg(rgb(theme.background))
                        .font_family(self.config.terminal.font().family.clone())
                        .text_size(px(11.))
                        .child(value),
                )
                .control(
                    ui::button(
                        theme,
                        format!("vault-entry-{index}-hide"),
                        fl!("settings-vault-hide", seconds = left),
                        true,
                    )
                    .on_click(cx.listener(|_, _, _, cx| DesktopVault::hide(cx))),
                ),
            None => {
                let reveal_name = name.clone();
                let label = if revealing {
                    fl!("settings-vault-working")
                } else {
                    fl!("settings-vault-reveal")
                };
                row.control(
                    ui::button(theme, format!("vault-entry-{index}-reveal"), label, idle).when(
                        idle,
                        |button| {
                            button.on_click(cx.listener(move |_, _, _, cx| {
                                DesktopVault::reveal(cx, reveal_name.clone());
                            }))
                        },
                    ),
                )
            }
        };
        let edit_entry = entry.clone();
        let can_edit = idle && self.vault.form.is_none();
        let delete_name = name;
        row.control(
            ui::button(
                theme,
                format!("vault-entry-{index}-edit"),
                fl!("settings-vault-edit"),
                can_edit,
            )
            .when(can_edit, |button| {
                button.on_click(cx.listener(move |this, _, window, cx| {
                    this.vault.form = Some(Form::new(Some(edit_entry.clone()), this, window, cx));
                    cx.notify();
                }))
            }),
        )
        .control(
            ui::button(
                theme,
                format!("vault-entry-{index}-delete"),
                fl!("settings-vault-delete"),
                idle,
            )
            .when(idle, |button| {
                button.on_click(cx.listener(move |this, _, _, cx| {
                    this.vault.deleting = Some(delete_name.clone());
                    cx.notify();
                }))
            }),
        )
    }
}

fn scope_text(summary: &ScopeSummary) -> String {
    match summary {
        ScopeSummary::Anywhere => fl!("settings-vault-scope-anywhere"),
        ScopeSummary::AnyComputer => fl!("settings-vault-scope-any"),
        ScopeSummary::ThisComputer => fl!("settings-vault-scope-this"),
        ScopeSummary::Computers(count) => fl!("settings-vault-scope-computers", count = *count),
        ScopeSummary::Repositories(count) => {
            fl!("settings-vault-scope-repositories", count = *count)
        }
    }
}
