//! The agents the inbox lists, read from the open windows.
// i18n: migrated

use crate::{
    SheprdWindow,
    agent_answers::Request,
    chat::{Target, next_steps},
    notifications::safe_text,
    overview::{Pick, Row, Sections, State},
    window::main_window::MainWindow,
};
use gpui::{App, WindowId};
use sheprd_chat_protocol::{EntryId, EntryKind, Transcript};
use std::cmp::Reverse;

/// Characters shown of what an agent said last.
const CONTEXT_LIMIT: usize = 400;

/// What can be done for an agent here.
#[derive(Clone, Debug, PartialEq)]
pub(super) enum Kind {
    /// Its chat waits on a request. One with no answers is decided there.
    Asks(Request),
    /// It waits in its own terminal, or on something only its chat shows.
    Waits { chat: bool },
    /// It finished; its chat may suggest what to send next.
    Finished(Option<Steps>),
}

/// A finished chat's suggested replies.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Steps {
    pub target: Target,
    pub entry: EntryId,
    pub chips: Vec<next_steps::Chip>,
}

#[derive(Clone, Debug, PartialEq)]
pub(super) struct Item {
    /// The window it was read from, which answers it.
    pub window: WindowId,
    pub row: Row,
    pub kind: Kind,
    /// What it said last.
    pub context: Option<String>,
}

impl Item {
    pub fn pick(&self) -> Pick {
        self.row.pick()
    }

    pub fn waiting(&self) -> bool {
        !matches!(self.kind, Kind::Finished(_))
    }

    /// Whether more can be done with it than opening it.
    fn rich(&self) -> bool {
        match &self.kind {
            Kind::Asks(_) | Kind::Finished(Some(_)) => true,
            Kind::Waits { chat } => *chat,
            Kind::Finished(None) => false,
        }
    }
}

/// Every agent waiting, longest first, then those that finished, latest
/// first; and how many work.
pub(super) fn gather(cx: &App) -> (Vec<Item>, usize) {
    let mut items: Vec<Item> = Vec::new();
    let mut working: Vec<Pick> = Vec::new();
    for main in MainWindow::all(cx) {
        let Ok(view) = main.read(cx) else {
            continue;
        };
        let sections = view.overview_sections(cx);
        // Pinned agents are listed apart, whatever they do.
        let pinned = sections
            .pinned
            .iter()
            .filter(|row| row.state == State::Working);
        for row in sections.working.iter().chain(pinned) {
            let pick = row.pick();
            if !working.contains(&pick) {
                working.push(pick);
            }
        }
        for item in view.inbox_items(main.window_id(), sections, cx) {
            // Two windows may list one agent; the one attached to its chat
            // can answer it.
            match items.iter_mut().find(|known| known.pick() == item.pick()) {
                Some(known) if !known.rich() && item.rich() => *known = item,
                Some(_) => {}
                None => items.push(item),
            }
        }
    }
    let (mut waiting, mut finished): (Vec<_>, Vec<_>) = items.into_iter().partition(Item::waiting);
    // One whose start nobody saw has waited an unknown time: last.
    waiting.sort_by_key(|item| (item.row.since.is_none(), item.row.since));
    finished.sort_by_key(|item| Reverse(item.row.since));
    waiting.append(&mut finished);
    (waiting, working.len())
}

impl SheprdWindow {
    /// This window's share of the inbox.
    pub(super) fn inbox_items(&self, window: WindowId, sections: Sections, cx: &App) -> Vec<Item> {
        let rows = sections
            .pinned
            .into_iter()
            .chain(sections.needs)
            .chain(sections.ready);
        rows.filter_map(|row| {
            let chat = self.overview_chat(&row);
            let transcript = chat.map(|chat| chat.session.transcript());
            let kind = match row.state {
                State::Blocked => match chat.and_then(Request::of) {
                    Some(request) => Kind::Asks(request),
                    None => Kind::Waits {
                        chat: chat.is_some(),
                    },
                },
                State::Done => Kind::Finished(chat.and_then(|chat| self.inbox_steps(chat, cx))),
                _ => return None,
            };
            let context = transcript
                .and_then(|transcript| last_said(transcript, matches!(kind, Kind::Finished(_))));
            Some(Item {
                window,
                context: context.or_else(|| {
                    let said = row.said.as_deref()?;
                    Some(safe_text(said, CONTEXT_LIMIT))
                }),
                row,
                kind,
            })
        })
        .collect()
    }

    fn inbox_steps(&self, chat: &crate::chat::chats::ChatPane, cx: &App) -> Option<Steps> {
        // Suggestions are sent through the selected host's chats only.
        let shown = self.chats.pane(&chat.target.pane_id)?;
        if shown.target != chat.target {
            return None;
        }
        let (offer, chips) = next_steps::current(
            chat.session.transcript(),
            chat.next.dismissed,
            &chat.next.hidden_hints,
            &self.chat_recommendations(chat, cx),
            &crate::text_shortcuts::Store::current(cx),
        )?;
        Some(Steps {
            target: chat.target.clone(),
            entry: offer.entry,
            chips,
        })
    }

    /// Sends suggestion `index` of `steps`. False when the chat moved on, or
    /// holds a draft or files of the user's, and nothing is sent.
    pub(super) fn send_inbox_step(
        &mut self,
        steps: &Steps,
        index: usize,
        cx: &mut gpui::Context<Self>,
    ) -> bool {
        let pane = steps.target.pane_id.as_str();
        let here = |view: &Self| {
            view.chats
                .pane(pane)
                .filter(|chat| chat.target == steps.target)
                .map(|chat| chat.next.dismissed)
        };
        let (Some(chip), Some(before)) = (steps.chips.get(index), here(self)) else {
            return false;
        };
        if before == Some(steps.entry) {
            return false;
        }
        self.send_chat_next_step(pane, steps.entry, chip, cx);
        // Sent suggestions are put away with the reply they came with.
        here(self) == Some(Some(steps.entry))
    }
}

/// The part of the agent's last message that says where things stand: its
/// start when it finished, its end when it goes on to ask.
pub(super) fn last_said(transcript: &Transcript, finished: bool) -> Option<String> {
    let text = transcript
        .entries
        .iter()
        .rev()
        .find_map(|entry| match &entry.kind {
            EntryKind::Agent { text } => Some(text.as_str()),
            _ => None,
        })?;
    let mut paragraphs: Vec<String> = vec![String::new()];
    for line in text.lines().map(str::trim) {
        // Directives to the chat, such as `::next`.
        if line.starts_with("::") {
            continue;
        }
        if line.is_empty() {
            paragraphs.push(String::new());
        } else if let Some(paragraph) = paragraphs.last_mut() {
            if !paragraph.is_empty() {
                paragraph.push(' ');
            }
            paragraph.push_str(line);
        }
    }
    let mut said = paragraphs.into_iter().filter(|text| !text.is_empty());
    let text = if finished {
        said.next()
    } else {
        said.next_back()
    }?;
    Some(safe_text(&text.replace("**", ""), CONTEXT_LIMIT))
}
