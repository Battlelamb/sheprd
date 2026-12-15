//! The interactive ruler is used only for a conversation with linked changes.
//! Keep prompt text in the chat. Git stores only opaque ids.
use crate::{
    SheprdWindow,
    chat::{
        Surface,
        chats::ChatPane,
        turns::{Turn, TurnsStamp, reading, turns},
    },
    checkpoint::{self, Checkout, Checkpoint, TurnKey},
};
use gpui::{Context, Window};
use sheprd_chat_protocol::EntryId;
use std::{collections::BTreeMap, rc::Rc};

#[derive(Clone, Debug, PartialEq)]
pub(super) struct Target {
    pub workspace: String,
    pub checkout: Checkout,
    pub chat: u128,
}

#[derive(Debug)]
pub(super) struct History {
    pub stamp: TurnsStamp,
    pub target: Target,
    pub links: BTreeMap<EntryId, Checkpoint>,
    pub rows: Vec<Turn>,
    pub selected: Option<EntryId>,
    pub total: Option<usize>,
    pub scroll: gpui::UniformListScrollHandle,
}

fn identity(chat: &ChatPane) -> Option<u128> {
    if let Some(thread) = &chat.session.transcript().thread {
        return uuid::Uuid::parse_str(&thread.id.to_string())
            .ok()
            .map(|id| id.as_u128());
    }
    u128::from_str_radix(chat.target.endpoint.as_str(), 16).ok()
}

impl SheprdWindow {
    pub(crate) fn bind_chat_checkpoints(&mut self) {
        let Some(endpoint) = self.endpoints.get(self.selected_endpoint) else {
            return;
        };
        for chat in self.chats.panes() {
            if !chat.attached() {
                continue;
            }
            let Some(entry) = chat.session.turn_prompt else {
                continue;
            };
            let Some(chat_id) = identity(chat) else {
                continue;
            };
            let key = TurnKey {
                chat: chat_id,
                entry: entry.0,
            };
            match &chat.target.surface {
                Surface::Herdr => {
                    self.checkpoints
                        .bind_prompt(&endpoint.id, &chat.target.pane_id, key)
                }
                Surface::Core(terminal) => {
                    if let Some(endpoint) =
                        self.core_host().and_then(|index| self.endpoints.get(index))
                    {
                        self.checkpoints.bind_prompt(
                            &format!("{}/herdr-2", endpoint.id),
                            terminal.as_ref(),
                            key,
                        );
                    }
                }
                Surface::RemoteCore { .. } => {}
            }
        }
    }

    fn history_target(&self, chat: &ChatPane) -> Option<Target> {
        let endpoint = self.endpoints.get(self.selected_endpoint)?;
        let sessions = self.sessions(self.selected_endpoint);
        let (session, pane) = match &chat.target.surface {
            Surface::Herdr => (sessions.herdr_1.as_ref()?, chat.target.pane_id.as_str()),
            Surface::Core(terminal) => (sessions.core.as_ref()?, terminal.as_ref()),
            Surface::RemoteCore { .. } => return None,
        };
        let agent = session.agents.iter().find(|agent| agent.pane == pane)?;
        let workspace = sessions.workspace(&agent.workspace)?;
        let host = if workspace.keeper == sheprd_session::Keeper::App {
            checkpoint::host_for(&sheprd_client::ConnectTarget::Local, true)?
        } else {
            checkpoint::host_for(&endpoint.connection.target, self.live.local_daemon_peer)?
        };
        Some(Target {
            workspace: workspace.id.clone(),
            checkout: Checkout::new(
                host,
                &workspace.worktree.as_ref()?.key,
                workspace.branch.as_deref(),
            )?,
            chat: identity(chat)?,
        })
    }

    pub(crate) fn refresh_chat_history(&mut self) -> bool {
        let target = (self.chat_ruler() && self.config.agent_checkpoints)
            .then(|| self.turns_pane())
            .flatten()
            .and_then(|(_, _, chat)| self.history_target(chat));
        self.checkpoints
            .track(target.as_ref().map(|target| target.checkout.clone()));
        let old = self.chat_turns.history.as_deref();
        let Some(target) = target else {
            return self.chat_turns.history.take().is_some();
        };
        let linked: BTreeMap<_, _> = self
            .checkpoints
            .linked_turns(&target.checkout, target.chat)
            .filter_map(|cp| Some((EntryId(cp.turn.as_ref()?.key.entry), cp)))
            .collect();
        if linked.is_empty() {
            return self.chat_turns.history.take().is_some();
        }
        let Some(stamp) = self.hosted_chat_turns_stamp() else {
            return false;
        };
        if let Some(old) = old
            && old.target == target
            && old.stamp == stamp
            && linked.values().copied().eq(old.links.values())
        {
            return false;
        }
        let links = linked
            .into_iter()
            .map(|(id, cp)| (id, cp.clone()))
            .collect();
        let Some(chat) = self.chats.pane(&stamp.pane) else {
            return false;
        };
        let entries = &chat.session.transcript().entries;
        let (rows, total) = turns(
            chat.session.older_prompts(),
            entries,
            chat.session.outline().gap(entries),
        );
        let selected = stamp
            .seeking
            .or_else(|| reading(&rows, stamp.top, stamp.following).map(|t| t.entry));
        let counted = chat.session.prompts_known()
            && rows
                .iter()
                .all(|t| t.hidden.is_none_or(|h| h.prompts.is_some()));
        let previous = old.filter(|old| old.target == target);
        let scroll = previous.map(|old| old.scroll.clone()).unwrap_or_default();
        if previous.is_none_or(|old| old.selected != selected)
            && let Some(index) = rows.iter().position(|t| Some(t.entry) == selected)
        {
            scroll.scroll_to_item(index, gpui::ScrollStrategy::Center);
        }
        self.chat_turns.history = Some(Rc::new(History {
            target,
            stamp,
            links,
            rows,
            selected,
            total: counted.then_some(total),
            scroll,
        }));
        true
    }

    /// Look up labels locally, so checkpoint metadata never contains prompts.
    pub(crate) fn checkpoint_prompt(
        &self,
        checkout: &Checkout,
        id: &str,
        before: bool,
    ) -> Option<&str> {
        let history = self
            .chat_turns
            .history
            .as_ref()
            .filter(|h| h.target.checkout == *checkout)?;
        let (entry, _) = history.links.iter().find(|(_, cp)| {
            if before {
                cp.turn.as_ref().is_some_and(|link| link.before == id)
            } else {
                cp.id == id
            }
        })?;
        let index = history
            .rows
            .binary_search_by_key(entry, |row| row.entry)
            .ok()?;
        let row = history.rows.get(index)?;
        (row.hidden.is_none() && !row.label.is_empty()).then_some(row.label.as_str())
    }

    pub(in crate::chat) fn has_turn_history(&self, chat: &ChatPane) -> bool {
        self.chat_turns.history.as_ref().is_some_and(|h| {
            h.stamp.pane == chat.target.pane_id && Some(h.target.chat) == identity(chat)
        })
    }

    pub(in crate::chat) fn open_chat_history(
        &mut self,
        pane: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(history) = self
            .chat_turns
            .history
            .clone()
            .filter(|h| h.stamp.pane == pane)
        {
            self.open_turn_history(&history, None, window, cx);
        }
    }

    pub(super) fn open_turn_history(
        &mut self,
        history: &History,
        restore: Option<EntryId>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.menu.page.is_some()
            || self
                .chats
                .pane(&history.stamp.pane)
                .and_then(|chat| self.history_target(chat))
                .as_ref()
                != Some(&history.target)
        {
            return;
        }
        self.open_workspace_menu(
            &history.target.workspace,
            gpui::Point::default(),
            window,
            cx,
        );
        if self.checkpoint_checkout().as_ref() != Some(&history.target.checkout) {
            self.dismiss_menu(window, cx);
            return;
        }
        self.open_checkpoints(window, cx);
        if let Some(entry) = restore
            && let Some(link) = history.links.get(&entry).and_then(|cp| cp.turn.as_ref())
            && let Some(view) = &mut self.checkpoints.view
        {
            view.wanted = Some(link.before.clone());
            view.confirming = Some(link.before.clone());
        }
    }
}
