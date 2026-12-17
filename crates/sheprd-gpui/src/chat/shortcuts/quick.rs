//! The text shortcuts listed in the composer's + menu, one click away.

use super::{Category, ChatPane, Choice, Completion, RootItem, Scope, SheprdWindow, TextShortcut};
use gpui::App;

impl Choice {
    pub(super) fn matches(&self, row: Completion<'_>) -> bool {
        match (self, row) {
            (Self::Shortcut(id), Completion::Shortcut(shortcut)) => id == &shortcut.id,
            (Self::Command(name), Completion::Command(command)) => name == &command.name,
            (Self::Model(id), Completion::Model(option)) => id == option,
            (Self::Resume, Completion::Resume) | (Self::Suggestions, Completion::Suggestions) => {
                true
            }
            _ => false,
        }
    }
}

/// Every visible shortcut in the synced order, pinned ones first. Taken when
/// the menu opens so rows keep their places while shortcuts are stacked.
pub(super) fn listed(shortcuts: &[TextShortcut]) -> Vec<Choice> {
    super::found(shortcuts, "")
        .map(|shortcut| Choice::Shortcut(shortcut.id.clone()))
        .collect()
}

pub(in crate::chat) struct RootMenu<'a> {
    pub(in crate::chat) items: Vec<RootItem>,
    pub(in crate::chat) quick: Vec<Option<Completion<'a>>>,
}

impl SheprdWindow {
    /// The root menu: tools and submenus first, then every shortcut, then
    /// Edit Shortcuts.
    pub(in crate::chat) fn chat_palette_root<'a>(
        &self,
        chat: &'a ChatPane,
        shortcuts: &'a [TextShortcut],
        cx: &App,
    ) -> RootMenu<'a> {
        // Ignore any submenu search, but check availability against the live draft and agent.
        let rows = chat.palette_rows_for(shortcuts, self.can_resume_chat(), Scope::Root, cx);
        let mut items = vec![RootItem::AttachFiles];
        if rows.iter().any(|row| row.category() == Category::Commands) {
            items.push(RootItem::Category(Category::Commands));
        }
        if rows.iter().any(|row| row.category() == Category::Skills) {
            items.push(RootItem::Category(Category::Skills));
        }
        if chat.attached()
            && self
                .chat_automations(&chat.target, crate::chat::view::chat_cwd(chat))
                .is_some()
        {
            items.push(RootItem::Automations);
        }
        let quick = chat
            .palette
            .quick
            .iter()
            .enumerate()
            .map(|(index, choice)| {
                let row = rows.iter().copied().find(|row| choice.matches(*row));
                if row.is_some() {
                    items.push(RootItem::Shortcut(index));
                }
                row
            })
            .collect();
        items.push(RootItem::EditShortcuts);
        RootMenu { items, quick }
    }
}

#[cfg(test)]
mod tests;
