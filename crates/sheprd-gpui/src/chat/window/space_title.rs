//! Names a kept linked-worktree space from its first chat prompt while the
//! space still holds a generated placeholder name (`worktree-green-meadow-54ab`).
//! Main checkouts and user-named spaces are never touched.

use crate::{
    SheprdWindow,
    browser::{Location, Scope, Store},
    chat::core_pane,
    core_terminals::Host,
};
use gpui::Context;
use sheprd_chat_protocol::{EntryKind, Transcript, assist, naming};

impl SheprdWindow {
    /// Renames any kept linked-worktree workspace that still holds a generated
    /// worktree placeholder name as soon as one of its driving chats has a
    /// transcript with a prompt.
    pub(in crate::chat) fn name_generated_core_spaces(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(store) = cx.try_global::<Store>() else {
            return false;
        };
        let has_generated = store
            .all_kept_workspaces()
            .iter()
            .any(|ws| !ws.custom && naming::generated_workspace(&ws.label));
        if !has_generated {
            return false;
        }

        let mut renames: Vec<(Scope, String, String)> = Vec::new();
        for tab in store.tabs() {
            let Some(Location::CoreTerminal {
                panes,
                observe: false,
                ..
            }) = &tab.location
            else {
                continue;
            };
            let Some(ws) = store.kept_workspace(&tab.scope, &tab.workspace_id) else {
                continue;
            };
            if ws.custom || !naming::generated_workspace(&ws.label) {
                continue;
            }
            let cwd = self
                .core_workspace_cwd(store, &tab.scope, &ws.id)
                .unwrap_or(&ws.cwd);
            if !self.core_terminals.is_linked_worktree(&tab.scope, cwd) {
                continue;
            }
            if renames
                .iter()
                .any(|(scope, id, _)| scope == &tab.scope && id == &tab.workspace_id)
            {
                continue;
            }
            let host = Host::of(&tab.scope);
            let title = panes.terminals().into_iter().find_map(|terminal| {
                let key = core_pane::key_on(&host, terminal);
                self.chats
                    .pane(&key)
                    .and_then(|pane| first_prompt_label(pane.session.transcript()))
            });
            if let Some(title) = title {
                renames.push((tab.scope.clone(), tab.workspace_id.clone(), title));
            }
        }

        if renames.is_empty() {
            return false;
        }
        let mut changed = false;
        for (scope, id, title) in renames {
            if Store::update(cx, |store| store.rename_kept(&scope, &id, &title)) {
                changed = true;
                // As the store keeps it, which may have cleaned it.
                let label = cx
                    .try_global::<Store>()
                    .and_then(|store| store.kept_workspace(&scope, &id))
                    .map(|workspace| workspace.label.clone());
                if let Some(label) = label {
                    Self::note_prompt_name(&scope, &id, &label, cx);
                }
            }
        }
        if changed {
            self.refresh_core_session(cx);
        }
        changed
    }
}

/// The first user prompt in `transcript` that says something, formatted as a
/// space label (at most [`naming::MAX_CHARS`] characters, no agent prefix).
pub(in crate::chat) fn first_prompt_label(transcript: &Transcript) -> Option<String> {
    transcript
        .entries
        .iter()
        .find_map(|entry| match &entry.kind {
            EntryKind::User { text, files, .. } => {
                let body = assist::typed(text, *files);
                let source = if body.trim().is_empty() {
                    text.as_str()
                } else {
                    body
                };
                naming::prompt_label(source)
            }
            _ => None,
        })
}
