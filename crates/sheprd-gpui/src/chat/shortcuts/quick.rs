//! Direct choices at the top of the composer's + menu.

use super::{Category, ChatPane, Choice, Completion, RootItem, Scope, SheprdWindow, TextShortcut};
use gpui::{App, Global};
use std::cmp::Reverse;

const LIMIT: usize = 3;

/// Keep a few more than we show, since agents offer different commands.
#[derive(Default)]
struct Recent(Vec<Choice>);

impl Global for Recent {}

impl Recent {
    fn record(&mut self, choice: Choice) {
        self.0.retain(|other| *other != choice);
        self.0.insert(0, choice);
        self.0.truncate(12);
    }
}

pub(super) fn record(choice: Choice, cx: &mut App) {
    cx.default_global::<Recent>().record(choice);
}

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

fn ranked(recent: &[Choice], available: &[Completion<'_>]) -> Vec<Choice> {
    let mut picks: Vec<_> = recent
        .iter()
        .filter(|choice| available.iter().any(|row| choice.matches(*row)))
        .take(LIMIT)
        .cloned()
        .collect();
    if picks.len() < LIMIT {
        // The synced list may be pinned or manually ordered. Keep that order for ties.
        let mut used: Vec<_> = available
            .iter()
            .filter_map(|&row| match row {
                Completion::Shortcut(s) if s.uses > 0 && !picks.iter().any(|c| c.matches(row)) => {
                    Some(s)
                }
                _ => None,
            })
            .collect();
        used.sort_by_key(|s| Reverse(s.uses));
        picks.extend(
            used.into_iter()
                .take(LIMIT - picks.len())
                .map(|s| Choice::Shortcut(s.id.clone())),
        );
    }
    picks
}

pub(super) fn suggestions(
    chat: &ChatPane,
    shortcuts: &[TextShortcut],
    resume: bool,
    cx: &App,
) -> Vec<Choice> {
    let recent = cx
        .try_global::<Recent>()
        .map_or(&[][..], |history| history.0.as_slice());
    let mut rows = chat.palette_rows_for(shortcuts, resume, Scope::Root, cx);
    rows.retain(|row| {
        matches!(row, Completion::Shortcut(_))
            || (recent.iter().any(|c| c.matches(*row)) && row.unavailable(chat, cx).is_none())
    });
    ranked(recent, &rows)
}

pub(in crate::chat) struct RootMenu<'a> {
    pub(in crate::chat) items: Vec<RootItem>,
    pub(in crate::chat) quick: Vec<Option<Completion<'a>>>,
}

impl SheprdWindow {
    pub(in crate::chat) fn chat_palette_root<'a>(
        &self,
        chat: &'a ChatPane,
        shortcuts: &'a [TextShortcut],
        cx: &App,
    ) -> RootMenu<'a> {
        // Ignore any submenu search, but check availability against the live draft and agent.
        let rows = chat.palette_rows_for(shortcuts, self.can_resume_chat(), Scope::Root, cx);
        let mut items = Vec::new();
        let quick = chat
            .palette
            .quick
            .iter()
            .enumerate()
            .map(|(index, choice)| {
                let row = rows
                    .iter()
                    .copied()
                    .find(|row| choice.matches(*row) && row.unavailable(chat, cx).is_none());
                if row.is_some() {
                    items.push(RootItem::Quick(index));
                }
                row
            })
            .collect();
        items.push(RootItem::AttachFiles);
        if chat.attached()
            && self
                .chat_automations(&chat.target, crate::chat::view::chat_cwd(chat))
                .is_some()
        {
            items.push(RootItem::Automations);
        }
        if rows.iter().any(|row| row.category() == Category::Commands) {
            items.push(RootItem::Category(Category::Commands));
        }
        items.push(RootItem::Category(Category::Shortcuts));
        if rows.iter().any(|row| row.category() == Category::Skills) {
            items.push(RootItem::Category(Category::Skills));
        }
        items.push(RootItem::EditShortcuts);
        RootMenu { items, quick }
    }
}

#[cfg(test)]
mod tests;
