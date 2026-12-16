//! One set of choices for the composer's + menu and slash completion.

use crate::{
    SheprdWindow,
    chat::{
        chats::{ChatInput, ChatPane, Menu},
        next_steps, resume,
        view::sign_in,
    },
    i18n::fl,
    text_shortcuts::{self, Store},
};
use gpui::{prelude::*, *};
use sheprd_chat_protocol::{OptionCategory, OptionKind, SlashCommand, Status, Transcript};
use sheprd_remote_control::control::shortcuts::TextShortcut;
use std::{cell::Cell, rc::Rc};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Category {
    Commands,
    Shortcuts,
    Skills,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum RootItem {
    AttachFiles,
    Automations,
    Category(Category),
    EditShortcuts,
}

impl RootItem {
    /// Whether a divider sits above this item in the root menu.
    pub(super) fn has_separator_before(self, seen_category: bool) -> bool {
        (matches!(self, Self::Category(_)) && !seen_category) || self == Self::EditShortcuts
    }
}

/// Child index of `items[index]` inside the root rows container, counting
/// dividers before the first category and before Edit Shortcuts.
fn root_row_index(items: &[RootItem], index: usize) -> usize {
    let mut row = 0;
    let mut seen_category = false;
    for (i, &item) in items.iter().enumerate() {
        if item.has_separator_before(seen_category) {
            row += 1;
        }
        if matches!(item, RootItem::Category(_)) {
            seen_category = true;
        }
        if i == index {
            return row;
        }
        row += 1;
    }
    row
}

#[derive(Default)]
pub(super) struct Palette {
    pub(super) category: Option<Category>,
    /// Active category filter tab in the inline `/` completion popover (`None` = All).
    pub(super) inline_category: Option<Category>,
    /// True once keyboard focus entered the open submenu (as opposed to hover preview).
    pub(super) submenu_active: bool,
    pub(super) root_selected: Option<RootItem>,
    pub(super) focus: Option<FocusHandle>,
    pub(super) root_bounds: Rc<Cell<Bounds<Pixels>>>,
    pub(super) submenu_bounds: Rc<Cell<Bounds<Pixels>>>,
    pointer: Option<Point<Pixels>>,
    pending: Option<Task<()>>,
    pub(super) root_scroll: ScrollHandle,
    pub(super) scroll: ScrollHandle,
    pub(super) dismissed: bool,
    // Only a browser opened from slash completion owns the typed query.
    slash_draft: Option<String>,
}

/// What choosing a text shortcut does to `draft`, the composer's text once a
/// slash query is taken out: sends it at once when nothing else was drafted
/// (`alone`), else joins it to the draft.
pub(super) fn applied(draft: &str, alone: bool, text: &str) -> (String, bool) {
    if alone && draft.trim().is_empty() {
        (text.to_owned(), true)
    } else {
        (text_shortcuts::drafted(draft, text), false)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Completion<'a> {
    Shortcut(&'a TextShortcut),
    Resume,
    Suggestions,
    Model(&'a str),
    Command(&'a SlashCommand),
}

impl Completion<'_> {
    pub(super) fn category(self) -> Category {
        match self {
            Self::Shortcut(_) => Category::Shortcuts,
            Self::Command(command) if command.name.starts_with("skill:") => Category::Skills,
            _ => Category::Commands,
        }
    }

    pub(super) fn unavailable(self, chat: &ChatPane, cx: &App) -> Option<String> {
        let Self::Command(command) = self else {
            return None;
        };
        if self.category() == Category::Skills {
            return None;
        }
        let transcript = chat.session.transcript();
        if transcript.status == Status::Working {
            return Some(fl!("chat-shortcuts-palette-wait"));
        }
        if transcript.agent.eq_ignore_ascii_case("codex")
            && matches!(command.name.as_str(), "review" | "compact")
        {
            let draft = chat.composer.as_ref()?.read(cx).text();
            if !chat.attachments.is_empty()
                || chat.uploading > 0
                || (!chat.replaces_query(draft) && !draft.trim().is_empty())
            {
                return Some(fl!("chat-shortcuts-palette-standalone"));
            }
        }
        None
    }

    pub(super) fn choice(self) -> Choice {
        match self {
            Self::Shortcut(shortcut) => Choice::Shortcut(shortcut.id.clone()),
            Self::Resume => Choice::Resume,
            Self::Suggestions => Choice::Suggestions,
            Self::Model(id) => Choice::Model(id.to_owned()),
            Self::Command(command) => Choice::Command(command.name.clone()),
        }
    }
}

/// Re-resolve a click against the live pane before applying it.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum Choice {
    Shortcut(String),
    Resume,
    Suggestions,
    Model(String),
    Command(String),
}

fn slash_query(text: &str) -> Option<&str> {
    text.strip_prefix('/')
        .filter(|q| !q.contains(|c: char| c.is_whitespace() || c == '/' || c == '\\'))
}

struct Filter<'a> {
    query: &'a str,
    category: Option<Category>,
    inline: bool,
    resume: bool,
    suggestions: bool,
    live: bool,
}

fn choices<'a>(
    shortcuts: &'a [TextShortcut],
    transcript: &'a Transcript,
    filter: Filter<'_>,
) -> Vec<Completion<'a>> {
    let query = filter.query.trim().trim_start_matches('/').to_lowercase();
    let includes = |category| filter.category.is_none_or(|selected| selected == category);
    let mut rows = Vec::new();
    let mut skills = Vec::new();
    let mut seen = std::collections::HashSet::new();
    if filter.live {
        for command in &transcript.commands {
            let name = command.name.as_str();
            if name.is_empty()
                || name == "skill:"
                || name.contains(|c: char| c.is_whitespace() || c.is_control() || c == '/')
                || !seen.insert(name)
                || name == next_steps::COMMAND
                || (filter.resume && name == resume::COMMAND)
            {
                continue;
            }
            let row = Completion::Command(command);
            if !includes(row.category()) {
                continue;
            }
            let skill = name.strip_prefix("skill:");
            let matches = if filter.inline && skill.is_none() {
                name.to_lowercase().starts_with(&query)
            } else {
                skill
                    .filter(|_| !query.contains(':'))
                    .unwrap_or(name)
                    .to_lowercase()
                    .contains(&query)
            };
            if !matches
                && (filter.inline
                    || !(command.description.to_lowercase().contains(&query)
                        || command
                            .hint
                            .as_ref()
                            .is_some_and(|hint| hint.to_lowercase().contains(&query))))
            {
                continue;
            }
            let group = if skill.is_some() {
                &mut skills
            } else {
                &mut rows
            };
            group.push(row);
        }
    }
    if includes(Category::Commands) {
        if filter.live
            && transcript.status == Status::Idle
            && !seen.contains("model")
            && "model".starts_with(&query)
            && let Some(option) = transcript.option(OptionCategory::Model)
            && matches!(&option.kind, OptionKind::Select { choices, .. } if !choices.is_empty())
        {
            rows.push(Completion::Model(&option.id));
        }
        if filter.resume && resume::COMMAND.starts_with(&query) {
            rows.push(Completion::Resume);
        }
        if filter.suggestions && next_steps::COMMAND.starts_with(&query) {
            rows.push(Completion::Suggestions);
        }
        // Exact local commands take precedence over similarly named agent commands and shortcuts.
        if filter.inline && filter.resume && query == resume::COMMAND {
            return vec![Completion::Resume];
        }
        if filter.inline && filter.suggestions && query == next_steps::COMMAND {
            return vec![Completion::Suggestions];
        }
    }
    if includes(Category::Shortcuts) {
        rows.extend(found(shortcuts, &query).map(Completion::Shortcut));
    }
    rows.extend(skills);
    rows
}

fn found<'a>(shortcuts: &'a [TextShortcut], query: &str) -> impl Iterator<Item = &'a TextShortcut> {
    shortcuts
        .iter()
        .filter(move |s| !s.is_reserved() && text_shortcuts::matches(s, query))
}

impl ChatPane {
    pub(super) fn reset_palette_selection(&mut self) {
        self.completion = 0;
        self.palette.scroll.set_offset(point(px(0.), px(0.)));
    }

    fn replaces_query(&self, draft: &str) -> bool {
        self.menu.is_none() || self.palette.slash_draft.as_deref() == Some(draft)
    }

    pub(super) fn shortcut_sends_immediately(&self, cx: &App) -> bool {
        let Some(input) = &self.composer else {
            return false;
        };
        let draft = input.read(cx).text();
        let base = if self.replaces_query(draft) {
            ""
        } else {
            draft
        };
        self.attachments.is_empty() && self.uploading == 0 && base.trim().is_empty()
    }

    pub(super) fn has_palette_category(
        &self,
        shortcuts: &[TextShortcut],
        resume: bool,
        category: Category,
        cx: &App,
    ) -> bool {
        let Some(input) = &self.composer else {
            return false;
        };
        let field = input.read(cx);
        let draft = field.text();
        if self.input() != ChatInput::Composer || sign_in::wants_code(self) || field.is_composing()
        {
            return false;
        }
        let transcript = self.session.transcript();
        let live = self.attached() && matches!(transcript.status, Status::Idle | Status::Working);
        !choices(
            shortcuts,
            transcript,
            Filter {
                query: "",
                inline: false,
                category: Some(category),
                live,
                resume: resume && (draft.is_empty() || resume::offered(draft)),
                suggestions: draft.is_empty()
                    || slash_query(draft).is_some_and(|q| next_steps::COMMAND.starts_with(q)),
            },
        )
        .is_empty()
    }

    pub(super) fn has_slash_query(&self, cx: &App) -> bool {
        self.composer
            .as_ref()
            .is_some_and(|input| slash_query(input.read(cx).text()).is_some())
    }

    pub(super) fn inline_palette_all<'a>(
        &'a self,
        shortcuts: &'a [TextShortcut],
        resume: bool,
        cx: &App,
    ) -> Vec<Completion<'a>> {
        self.palette_rows_for(shortcuts, resume, Some(None), cx)
    }

    pub(super) fn palette_rows<'a>(
        &'a self,
        shortcuts: &'a [TextShortcut],
        resume: bool,
        cx: &App,
    ) -> Vec<Completion<'a>> {
        self.palette_rows_for(shortcuts, resume, None, cx)
    }

    fn palette_rows_for<'a>(
        &'a self,
        shortcuts: &'a [TextShortcut],
        resume: bool,
        inline_override: Option<Option<Category>>,
        cx: &App,
    ) -> Vec<Completion<'a>> {
        let Some(input) = &self.composer else {
            return Vec::new();
        };
        let field = input.read(cx);
        let draft = field.text();
        if self.input() != ChatInput::Composer || sign_in::wants_code(self) || field.is_composing()
        {
            return Vec::new();
        }
        let inline = self.menu.is_none();
        let (query, category) = match &self.menu {
            Some(Menu::Shortcuts) => {
                if inline_override.is_some() {
                    return Vec::new();
                }
                let Some(category) = self.palette.category else {
                    return Vec::new();
                };
                let query = self
                    .menu_search
                    .as_ref()
                    .map_or("", |(input, _)| input.read(cx).text());
                (query, Some(category))
            }
            None if !self.palette.dismissed
                && !self.long_form.preview
                && field.selection() == (draft.len()..draft.len()) =>
            {
                let Some(query) = slash_query(draft) else {
                    return Vec::new();
                };
                (
                    query,
                    inline_override.unwrap_or(self.palette.inline_category),
                )
            }
            _ => return Vec::new(),
        };
        let transcript = self.session.transcript();
        let live = self.attached() && matches!(transcript.status, Status::Idle | Status::Working);
        choices(
            shortcuts,
            transcript,
            Filter {
                query,
                inline,
                category,
                live,
                resume: resume && (draft.is_empty() || resume::offered(draft)),
                suggestions: draft.is_empty()
                    || slash_query(draft).is_some_and(|q| next_steps::COMMAND.starts_with(q)),
            },
        )
    }
}

impl SheprdWindow {
    pub(super) fn chat_palette_root_items(
        &self,
        chat: &ChatPane,
        shortcuts: &[TextShortcut],
        cx: &App,
    ) -> Vec<RootItem> {
        let resume = self.can_resume_chat();
        let mut items = vec![RootItem::AttachFiles];
        if chat.attached()
            && self
                .chat_automations(&chat.target, crate::chat::view::chat_cwd(chat))
                .is_some()
        {
            items.push(RootItem::Automations);
        }
        if chat.has_palette_category(shortcuts, resume, Category::Commands, cx) {
            items.push(RootItem::Category(Category::Commands));
        }
        items.push(RootItem::Category(Category::Shortcuts));
        if chat.has_palette_category(shortcuts, resume, Category::Skills, cx) {
            items.push(RootItem::Category(Category::Skills));
        }
        items.push(RootItem::EditShortcuts);
        items
    }

    fn apply_chat_palette_hover(
        &mut self,
        pane_id: &str,
        item: RootItem,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(pane) = self.chats.pane_mut(pane_id) else {
            return;
        };
        if pane.menu != Some(Menu::Shortcuts) {
            return;
        }
        pane.palette.root_selected = Some(item);
        match item {
            RootItem::Category(category) => {
                if pane.palette.category != Some(category) {
                    pane.palette.category = Some(category);
                    pane.palette.submenu_active = false;
                    pane.palette.submenu_bounds.set(Bounds::default());
                    pane.reset_palette_selection();
                    if let Some((search, _)) = &pane.menu_search {
                        search.update(cx, |input, cx| input.clear(cx));
                    }
                }
            }
            RootItem::AttachFiles | RootItem::Automations | RootItem::EditShortcuts => {
                let restore_root = pane.palette.category.is_some()
                    && pane
                        .menu_search
                        .as_ref()
                        .is_some_and(|(search, _)| search.read(cx).focus.is_focused(window));
                pane.palette.category = None;
                pane.palette.submenu_active = false;
                pane.palette.submenu_bounds.set(Bounds::default());
                if restore_root && let Some(focus) = pane.palette.focus.clone() {
                    window.focus(&focus, cx);
                }
            }
        }
        cx.notify();
    }

    pub(super) fn hover_chat_palette_root(
        &mut self,
        pane_id: &str,
        item: RootItem,
        position: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(pane) = self.chats.pane_mut(pane_id) else {
            return;
        };
        if pane.menu != Some(Menu::Shortcuts) {
            return;
        }
        let previous = pane.palette.pointer.replace(position);
        if previous == Some(position) {
            return;
        }
        pane.palette.pending = None;
        if pane.palette.root_selected == Some(item)
            && match item {
                RootItem::Category(category) => pane.palette.category == Some(category),
                _ => pane.palette.category.is_none(),
            }
        {
            return;
        }
        if pane.palette.category.is_some() {
            let child = pane.palette.submenu_bounds.get();
            if child.size.width > px(0.)
                && previous.is_some_and(|from| {
                    crate::menus::in_window::towards_child(from, position, child)
                })
            {
                let pane_id = pane_id.to_owned();
                pane.palette.pending = Some(cx.spawn_in(window, async move |this, cx| {
                    cx.background_executor()
                        .timer(std::time::Duration::from_millis(150))
                        .await;
                    let _ = this.update_in(cx, |this, window, cx| {
                        this.apply_chat_palette_hover(&pane_id, item, window, cx);
                    });
                }));
                return;
            }
        }
        self.apply_chat_palette_hover(pane_id, item, window, cx);
    }

    pub(super) fn cancel_chat_palette_pending(&mut self, pane_id: &str) {
        if let Some(pane) = self.chats.pane_mut(pane_id) {
            pane.palette.pending = None;
        }
    }

    pub(super) fn activate_chat_palette_root(
        &mut self,
        pane_id: &str,
        item: RootItem,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match item {
            RootItem::AttachFiles => {
                self.toggle_chat_shortcuts(pane_id, window, cx);
                self.browse_chat_files(pane_id, window, cx);
            }
            RootItem::Automations => {
                self.toggle_chat_menu(pane_id, Menu::Automations, window, cx);
            }
            RootItem::Category(category) => {
                self.browse_chat_category(pane_id, Some(category), window, cx);
            }
            RootItem::EditShortcuts => {
                self.edit_chat_shortcuts(pane_id, window, cx);
            }
        }
    }

    pub(super) fn chat_palette_root_key(
        &mut self,
        pane_id: &str,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if event.keystroke.modifiers.modified() {
            return;
        }
        let Some(pane) = self.chats.pane(pane_id) else {
            return;
        };
        if pane.menu != Some(Menu::Shortcuts)
            || !pane
                .palette
                .focus
                .as_ref()
                .is_some_and(|focus| focus.is_focused(window))
        {
            return;
        }
        let list = Store::current(cx);
        let items = self.chat_palette_root_items(pane, &list.shortcuts, cx);
        if items.is_empty() {
            return;
        }
        let key = event.keystroke.key.as_str();
        match key {
            "escape" => {
                self.toggle_chat_shortcuts(pane_id, window, cx);
            }
            "up" | "down" | "home" | "end" => {
                let current = pane
                    .palette
                    .root_selected
                    .and_then(|sel| items.iter().position(|item| *item == sel));
                let next = match (key, current) {
                    ("down", Some(i)) => (i + 1) % items.len(),
                    ("up", Some(i)) => (i + items.len() - 1) % items.len(),
                    ("end", _) | ("up", None) => items.len() - 1,
                    _ => 0,
                };
                let item = items[next];
                let row = root_row_index(&items, next);
                if let Some(pane) = self.chats.pane_mut(pane_id) {
                    pane.palette.pending = None;
                    pane.palette.pointer = Some(window.mouse_position());
                    pane.palette.root_selected = Some(item);
                    pane.palette.category = None;
                    pane.palette.submenu_active = false;
                    pane.palette.submenu_bounds.set(Bounds::default());
                    pane.palette.root_scroll.scroll_to_item(row);
                }
                cx.notify();
            }
            "right" => {
                if let Some(RootItem::Category(category)) = pane.palette.root_selected {
                    self.browse_chat_category(pane_id, Some(category), window, cx);
                } else {
                    return;
                }
            }
            "enter" | "space" => {
                let Some(item) = pane.palette.root_selected else {
                    return;
                };
                self.activate_chat_palette_root(pane_id, item, window, cx);
            }
            _ => return,
        }
        cx.stop_propagation();
        window.prevent_default();
    }

    pub(super) fn browse_chat_category(
        &mut self,
        pane_id: &str,
        category: Option<Category>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(pane) = self.chats.pane(pane_id) else {
            return;
        };
        if pane.menu.is_none() {
            self.toggle_chat_shortcuts(pane_id, window, cx);
        }
        let Some(pane) = self.chats.pane_mut(pane_id) else {
            return;
        };
        if pane.menu != Some(Menu::Shortcuts) {
            return;
        }
        pane.palette.pending = None;
        let changed = pane.palette.category != category;
        pane.palette.category = category;
        pane.palette.submenu_active = category.is_some();
        if let Some(cat) = category {
            pane.palette.root_selected = Some(RootItem::Category(cat));
            if changed {
                pane.palette.submenu_bounds.set(Bounds::default());
                pane.reset_palette_selection();
                if let Some((search, _)) = &pane.menu_search {
                    search.update(cx, |input, cx| input.clear(cx));
                }
            }
            if let Some((search, _)) = &pane.menu_search {
                window.focus(&search.read(cx).focus.clone(), cx);
            }
        } else {
            pane.palette.submenu_bounds.set(Bounds::default());
            pane.reset_palette_selection();
            if let Some((search, _)) = &pane.menu_search {
                search.update(cx, |input, cx| input.clear(cx));
            }
            if let Some(focus) = pane.palette.focus.clone() {
                window.focus(&focus, cx);
            }
        }
        cx.notify();
    }

    pub(super) fn select_chat_inline_category(
        &mut self,
        pane_id: &str,
        category: Option<Category>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let focus = {
            let Some(pane) = self.chats.pane_mut(pane_id) else {
                return;
            };
            if pane.menu.is_some() {
                return;
            }
            if pane.palette.inline_category != category {
                pane.palette.inline_category = category;
                pane.reset_palette_selection();
            }
            pane.composer
                .as_ref()
                .map(|input| input.read(cx).focus.clone())
        };
        if let Some(focus) = focus {
            window.focus(&focus, cx);
        }
        cx.notify();
    }

    pub(super) fn chat_palette_key(
        &mut self,
        pane_id: &str,
        key: &str,
        stage: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let resume = self.can_resume_chat();
        let Some(pane) = self.chats.pane_mut(pane_id) else {
            return false;
        };
        let browser = pane.menu == Some(Menu::Shortcuts);
        if key == "escape" && pane.menu == Some(Menu::Automations) {
            self.toggle_chat_menu(pane_id, Menu::Automations, window, cx);
            return true;
        }
        if browser && key == "escape" {
            self.toggle_chat_shortcuts(pane_id, window, cx);
            return true;
        }
        if browser && key == "left" && pane.palette.category.is_some() {
            self.browse_chat_category(pane_id, None, window, cx);
            return true;
        }
        let list = Store::current(cx);
        let rows = pane.palette_rows(&list.shortcuts, resume, cx);
        if rows.is_empty() {
            if !browser
                && !pane
                    .inline_palette_all(&list.shortcuts, resume, cx)
                    .is_empty()
            {
                return match key {
                    "escape" => {
                        pane.palette.dismissed = true;
                        pane.palette.inline_category = None;
                        cx.notify();
                        true
                    }
                    "enter" if !pane.long_form.open => true,
                    "tab" => true,
                    _ => false,
                };
            }
            return browser;
        }
        let selected = pane.completion.min(rows.len() - 1);
        match key {
            "up" | "down" => {
                let index = if key == "up" {
                    selected.saturating_sub(1)
                } else {
                    (selected + 1).min(rows.len() - 1)
                };
                let target = if browser || pane.palette.inline_category.is_some() {
                    index
                } else {
                    // Each category contributes one heading before its first row.
                    let groups = rows
                        .windows(2)
                        .take(index)
                        .filter(|pair| pair[0].category() != pair[1].category())
                        .count()
                        + 1;
                    if index == 0 { 0 } else { index + groups }
                };
                if browser {
                    pane.palette.submenu_active = true;
                }
                pane.palette.scroll.scroll_to_item(target);
                pane.completion = index;
            }
            "escape" => {
                pane.palette.dismissed = true;
                pane.palette.inline_category = None;
            }
            "enter" if pane.long_form.open && !browser => return false,
            "enter" | "tab" => {
                if let Some(row) = rows.get(selected) {
                    if stage && !matches!(row, Completion::Shortcut(_)) {
                        return false;
                    }
                    let choice = row.choice();
                    self.pick_palette_choice(pane_id, &choice, stage, window, cx);
                }
            }
            _ => return false,
        }
        cx.notify();
        true
    }

    pub(super) fn pick_palette_choice(
        &mut self,
        pane_id: &str,
        choice: &Choice,
        stage: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(pane) = self.chats.pane(pane_id) else {
            return;
        };
        let list = Store::current(cx);
        let Some(row) = pane
            .palette_rows(&list.shortcuts, self.can_resume_chat(), cx)
            .into_iter()
            .find(|row| &row.choice() == choice)
        else {
            return;
        };
        let Some(input) = pane.composer.clone() else {
            return;
        };
        if row.unavailable(pane, cx).is_some() {
            return;
        }
        let browser = pane.menu == Some(Menu::Shortcuts);
        let draft = input.read(cx).text();
        let replace = pane.replaces_query(draft);
        let base = if replace { "" } else { draft };
        let nothing_else = pane.attachments.is_empty() && pane.uploading == 0;
        let (next, used, send) = match row {
            Completion::Suggestions => {
                if let Some(pane) = self.chats.pane_mut(pane_id) {
                    pane.palette.inline_category = None;
                }
                return self.open_chat_suggestions(pane_id, window, cx);
            }
            Completion::Resume => {
                if pane.long_form.open {
                    self.toggle_chat_long_form(pane_id, window, cx);
                }
                if let Some(pane) = self.chats.pane_mut(pane_id) {
                    pane.palette.inline_category = None;
                }
                return self.open_chat_resume(pane_id, window, cx);
            }
            Completion::Model(id) => {
                let menu = Menu::Setting(id.to_owned());
                if replace {
                    input.update(cx, |field, cx| field.clear(cx));
                }
                if let Some(pane) = self.chats.pane_mut(pane_id) {
                    pane.palette.inline_category = None;
                }
                return self.toggle_chat_menu(pane_id, menu, window, cx);
            }
            Completion::Command(command) => (format!("/{} {base}", command.name), None, false),
            Completion::Shortcut(s) => {
                if stage {
                    (
                        text_shortcuts::drafted_line(base, &s.text),
                        Some(s.id.clone()),
                        false,
                    )
                } else {
                    let (text, send) = applied(base, nothing_else, &s.text);
                    (text, Some(s.id.clone()), send)
                }
            }
        };
        let keep = stage && browser && used.is_some();
        if browser && !keep {
            self.toggle_chat_shortcuts(pane_id, window, cx);
        }
        input.update(cx, |field, cx| field.set_text_at(&next, next.len(), cx));
        if send {
            self.submit_chat_prompt(pane_id, &input, cx);
        }
        if let Some(pane) = self.chats.pane_mut(pane_id) {
            pane.history.stop();
            pane.palette.slash_draft = None;
            pane.palette.inline_category = None;
            let current = input.read(cx).text();
            pane.send = pane.send_button(current);
            if let Some(id) = used {
                if keep {
                    pane.pending_shortcut_uses.push(id);
                } else {
                    Store::record_use(cx, &id);
                }
            }
        }
        if !keep {
            window.focus(&input.read(cx).focus.clone(), cx);
        }
        self.redraw_terminal(cx);
        cx.notify();
    }

    pub(super) fn flush_chat_shortcut_uses(&mut self, pane_id: &str, cx: &mut Context<Self>) {
        if let Some(pane) = self.chats.pane_mut(pane_id)
            && !pane.pending_shortcut_uses.is_empty()
        {
            Store::record_uses(cx, &std::mem::take(&mut pane.pending_shortcut_uses));
        }
    }

    pub(super) fn toggle_chat_shortcuts(
        &mut self,
        pane_id: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(pane) = self.chats.pane(pane_id) else {
            return;
        };
        if pane
            .composer
            .as_ref()
            .is_some_and(|field| field.read(cx).is_composing())
        {
            return;
        }
        let inline = pane.menu.is_none()
            && !pane
                .inline_palette_all(&Store::current(cx).shortcuts, self.can_resume_chat(), cx)
                .is_empty();
        if pane.long_form.preview {
            self.set_chat_long_form_preview(pane_id, false, window, cx);
        }
        self.toggle_chat_menu(pane_id, Menu::Shortcuts, window, cx);
        if let Some(pane) = self.chats.pane_mut(pane_id) {
            pane.palette.inline_category = None;
            if inline {
                pane.palette.slash_draft = pane
                    .composer
                    .as_ref()
                    .map(|input| input.read(cx).text().to_owned());
            }
        }
    }

    pub(super) fn edit_chat_shortcuts(
        &mut self,
        pane_id: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self
            .chats
            .pane(pane_id)
            .is_some_and(|p| p.menu == Some(Menu::Shortcuts))
        {
            self.toggle_chat_shortcuts(pane_id, window, cx);
        }
        crate::settings_window::open_text_shortcuts(cx.entity().downgrade(), cx);
    }
}

#[cfg(test)]
mod tests;
