//! Settings > Vault's last card: fleet sync with **Sync now** and its
//! status, and the unlock methods with enroll, remove, and the hardware
//! key check. Every button starts a [`DesktopVault`] worker and shows its
//! busy label at once.

use super::{SettingsWindow, pill, ui};
use crate::{
    fleet::Fleet,
    i18n::fl,
    vault::{Busy, DesktopVault},
};
use gpui::{Context, prelude::*};
use sheprd_credentials::vault::UnlockMethod;
use std::time::{SystemTime, UNIX_EPOCH};

/// What the sync row says, read from the vault global.
#[derive(Default)]
struct SyncLine {
    configured: bool,
    peers: usize,
    pending: usize,
    resync: bool,
    /// When and whether the last sync worked.
    last: Option<(u64, bool)>,
}

impl SyncLine {
    fn read(vault: &DesktopVault) -> Self {
        let ui = vault.sync_ui();
        let saved = vault.snapshot().and_then(|snapshot| snapshot.sync.clone());
        let (pending, resync, last) = match (ui.status(), saved) {
            (Some(status), _) => (
                status.pending,
                status.resync_required,
                status.last.as_ref().map(|last| (last.at_secs, last.ok)),
            ),
            (None, Some(saved)) => (
                saved.pending,
                saved.resync_required,
                saved.last.map(|last| (last.at_secs, last.ok)),
            ),
            (None, None) => (0, false, None),
        };
        Self {
            configured: ui.configured(),
            peers: ui.peers(),
            pending,
            resync,
            last,
        }
    }

    fn describe(&self, member: bool) -> String {
        if !self.configured {
            return if member {
                fl!("settings-vault-sync-member")
            } else {
                fl!("settings-vault-sync-none")
            };
        }
        let last = match self.last {
            None => fl!("settings-vault-sync-never"),
            Some((at, true)) => fl!("settings-vault-sync-last-ok", ago = ago(at)),
            Some((at, false)) => fl!("settings-vault-sync-last-failed", ago = ago(at)),
        };
        format!(
            "{} · {last}",
            fl!("settings-vault-sync-peers", count = self.peers)
        )
    }
}

/// "just now", "5 min ago", "3 h ago", "2 d ago".
fn ago(at_secs: u64) -> String {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_secs());
    let secs = now.saturating_sub(at_secs);
    match secs {
        0..60 => fl!("settings-vault-ago-now"),
        60..3_600 => fl!("settings-vault-ago-minutes", count = secs / 60),
        3_600..86_400 => fl!("settings-vault-ago-hours", count = secs / 3_600),
        _ => fl!("settings-vault-ago-days", count = secs / 86_400),
    }
}

/// The first and last characters of a long id.
fn short(id: &str) -> String {
    let chars: Vec<char> = id.chars().collect();
    if chars.len() <= 12 {
        return id.to_owned();
    }
    let head: String = chars[..6].iter().collect();
    let tail: String = chars[chars.len() - 4..].iter().collect();
    format!("{head}…{tail}")
}

pub(super) fn method_label(method: &UnlockMethod) -> String {
    match method {
        UnlockMethod::PlatformKeyring => fl!("settings-vault-method-keyring"),
        UnlockMethod::TouchId => fl!("settings-vault-method-touch-id"),
        UnlockMethod::WindowsHello => fl!("settings-vault-method-hello"),
        UnlockMethod::Fido2 { .. } => fl!("settings-vault-method-fido2"),
        UnlockMethod::CardGpg { fingerprint } => {
            format!(
                "{} · {}",
                fl!("settings-vault-method-gpg"),
                short(fingerprint)
            )
        }
        UnlockMethod::PairedPhone { device_id } => {
            format!(
                "{} · {}",
                fl!("settings-vault-method-phone"),
                short(device_id)
            )
        }
    }
}

impl SettingsWindow {
    /// Fleet sync, then each unlock method and what may enroll.
    pub(super) fn vault_sync_rows(&self, cx: &mut Context<Self>) -> Vec<ui::Row> {
        let theme = &self.theme;
        let member = Fleet::member_of(cx).is_some();
        let Some(vault) = DesktopVault::get(cx) else {
            return vec![
                ui::row(theme, "vault-sync", fl!("settings-vault-sync"))
                    .description(fl!("settings-vault-reading")),
                ui::row(theme, "vault-methods", fl!("settings-vault-methods"))
                    .description(fl!("settings-vault-reading"))
                    .last(),
            ];
        };
        let busy = vault.busy();
        let idle = busy.is_none();
        let line = SyncLine::read(vault);
        let methods = vault
            .snapshot()
            .map(|snapshot| snapshot.methods.clone())
            .unwrap_or_default();
        let phones = vault.sync_ui().phones_to_enroll(&methods);
        let card = vault.sync_ui().card().cloned();

        let mut sync = ui::row(theme, "vault-sync", fl!("settings-vault-sync"))
            .description(line.describe(member));
        if line.resync {
            sync = sync.control(pill(
                theme,
                "vault-sync-resync".to_owned(),
                fl!("settings-vault-sync-resync"),
            ));
        }
        if line.pending > 0 {
            sync = sync.control(pill(
                theme,
                "vault-sync-pending".to_owned(),
                fl!("settings-vault-sync-pending", count = line.pending),
            ));
        }
        if line.last.is_some_and(|(_, ok)| !ok) {
            sync = sync.dot(theme.ink(theme.palette[1]));
        }
        let label = if busy == Some(Busy::Syncing) {
            fl!("settings-vault-syncing")
        } else {
            fl!("settings-vault-sync-now")
        };
        sync = sync.control(ui::button(theme, "vault-sync-now", label, idle).when(
            idle,
            |button| {
                button.on_click(cx.listener(|_, _, _, cx| {
                    DesktopVault::sync_now(cx);
                }))
            },
        ));

        let enrolled = if methods.is_empty() {
            fl!("settings-vault-methods-none")
        } else {
            fl!("settings-vault-methods-description")
        };
        let mut rows = vec![
            sync,
            ui::row(theme, "vault-methods", fl!("settings-vault-methods")).description(enrolled),
        ];
        let removable = idle && methods.len() > 1;
        for (index, method) in methods.iter().enumerate() {
            let method = method.clone();
            let label = if busy == Some(Busy::Removing) {
                fl!("settings-vault-working")
            } else {
                fl!("settings-vault-method-remove")
            };
            rows.push(
                ui::row(
                    theme,
                    format!("vault-method-{index}"),
                    method_label(&method),
                )
                .control(
                    ui::button(
                        theme,
                        format!("vault-method-{index}-remove"),
                        label,
                        removable,
                    )
                    .when(removable, |button| {
                        button.on_click(cx.listener(move |_, _, _, cx| {
                            DesktopVault::remove_method(cx, method.clone());
                        }))
                    }),
                ),
            );
        }
        for (index, phone) in phones.into_iter().enumerate() {
            let label = if busy == Some(Busy::Enrolling) {
                fl!("settings-vault-working")
            } else {
                fl!("settings-vault-enroll")
            };
            rows.push(
                ui::row(
                    theme,
                    format!("vault-enroll-phone-{index}"),
                    fl!("settings-vault-enroll-phone", phone = short(&phone)),
                )
                .description(fl!("settings-vault-enroll-phone-description"))
                .control(
                    ui::button(theme, format!("vault-enroll-phone-{index}-go"), label, idle).when(
                        idle,
                        |button| {
                            button.on_click(cx.listener(move |_, _, _, cx| {
                                DesktopVault::enroll_phone(cx, phone.clone());
                            }))
                        },
                    ),
                ),
            );
        }
        let hardware = match &card {
            None => fl!("settings-vault-hardware-unchecked"),
            Some(Ok(card)) => fl!(
                "settings-vault-hardware-card",
                serial = card.serial.clone(),
                key = short(&card.fingerprint)
            ),
            Some(Err(why)) => crate::notifications::safe_text(why, 200),
        };
        let label = if busy == Some(Busy::CheckingCard) {
            fl!("settings-vault-hardware-checking")
        } else {
            fl!("settings-vault-hardware-check")
        };
        let mut hardware_row = ui::row(theme, "vault-hardware", fl!("settings-vault-hardware"))
            .description(hardware)
            .control(
                ui::button(theme, "vault-hardware-check", label, idle).when(idle, |button| {
                    button.on_click(cx.listener(|_, _, _, cx| {
                        DesktopVault::check_card(cx);
                    }))
                }),
            );
        if matches!(card, Some(Ok(_))) {
            hardware_row = hardware_row.dot(theme.ink(theme.palette[2]));
        }
        rows.push(hardware_row.last());
        rows
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn ids_shorten_and_ages_read_plainly() {
        assert_eq!(short("abc"), "abc");
        assert_eq!(short(&"a1".repeat(32)), "a1a1a1…a1a1");
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_secs();
        assert_eq!(ago(now), fl!("settings-vault-ago-now"));
        assert_eq!(ago(now - 300), fl!("settings-vault-ago-minutes", count = 5));
    }
}
