//! The Notifications page's Inbox section: the system-wide shortcut that
//! opens the floating inbox, and why it does not work when it does not.
// i18n: migrated
use super::{SettingsWindow, ui};
use crate::{i18n::fl, inbox::shortcut, settings_window::inputs::DropdownField};
use gpui::{prelude::*, *};

impl SettingsWindow {
    pub(super) fn inbox_settings(&self, cx: &mut Context<Self>) -> [AnyElement; 2] {
        let theme = &self.theme;
        let configured = &self.config.inbox.shortcut;
        let choices = inbox_shortcuts(configured);
        let selected = choices
            .iter()
            .position(|choice| choice == configured)
            .unwrap_or(0);
        let options = choices
            .iter()
            .map(|choice| {
                SharedString::from(if choice.is_empty() {
                    fl!("settings-inbox-shortcut-off")
                } else {
                    shortcut::label(choice)
                })
            })
            .collect();
        let mut description = fl!("settings-inbox-shortcut-description");
        let trouble = shortcut::trouble(cx);
        if let Some(trouble) = &trouble {
            description = format!("{description} {trouble}");
        }
        let mut row = self
            .dropdown_row(
                cx,
                DropdownField::InboxShortcut,
                "notif-inbox-shortcut",
                fl!("settings-inbox-shortcut"),
                description,
                options,
                selected,
                true,
            )
            .tag(ui::Source::Sheprd);
        if trouble.is_some() {
            row = row.dot(theme.ink(theme.palette[3]));
        }
        [
            ui::section(
                theme,
                &fl!("settings-inbox-section"),
                Some(ui::Source::Sheprd),
            )
            .into_any_element(),
            ui::card(theme).child(row.last()).into_any_element(),
        ]
    }
}

/// What the shortcut row offers: none, the usual ones, and `configured` when
/// it is neither.
pub(in crate::settings_window) fn inbox_shortcuts(configured: &str) -> Vec<String> {
    let mut choices: Vec<String> = std::iter::once("")
        .chain(shortcut::CHOICES)
        .map(str::to_owned)
        .collect();
    if !choices.iter().any(|choice| choice == configured) {
        choices.push(configured.to_owned());
    }
    choices
}
