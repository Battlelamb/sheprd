//! Resolving, filtering, opening, and discarding saved chat drafts across
//! every host and worktree.

use super::{Draft, Drafts, Place};
use crate::{
    SheprdWindow,
    browser::{Location, Store as BrowserStore},
    chat::{chats::Menu, core_pane},
    core_terminals::Host,
    sidebar::{AgentTarget, Listed},
};
use gpui::{App, Context, Window};
use sheprd_backend::TerminalId;

/// Where a live draft's chat runs, so clicking it switches directly to its
/// host, worktree, tab, and pane.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(in crate::chat) enum DraftTarget {
    /// Matched a live listed agent (Herdr 1 or Herdr 2 / core).
    Listed {
        endpoint: String,
        workspace: Option<String>,
        target: AgentTarget,
    },
    /// A live Herdr 1 pane on a known endpoint.
    HerdrPane {
        endpoint: String,
        workspace: Option<String>,
        pane: String,
    },
    /// A live herdr-core terminal on a known endpoint.
    CoreTerminal {
        endpoint_index: usize,
        workspace: Option<String>,
        terminal: TerminalId,
    },
}

/// One saved draft resolved against live hosts and workspaces for the popover.
#[derive(Clone, Debug)]
pub(in crate::chat) struct ResolvedDraft {
    pub(in crate::chat) place: Place,
    pub(in crate::chat) text: String,
    pub(in crate::chat) workspace: Option<String>,
    pub(in crate::chat) agent: Option<String>,
    pub(in crate::chat) host: Option<String>,
    pub(in crate::chat) updated_ms: Option<u64>,
    pub(in crate::chat) current: bool,
    pub(in crate::chat) target: Option<DraftTarget>,
}

/// Filters resolved drafts by `query` across draft text, workspace/worktree,
/// agent name, and host label (case-insensitive substring match).
pub(in crate::chat) fn matching<'a>(
    items: &'a [ResolvedDraft],
    query: &str,
) -> impl Iterator<Item = &'a ResolvedDraft> {
    let query = query.trim().to_lowercase();
    items.iter().filter(move |item| {
        if query.is_empty() {
            return true;
        }
        let has = |value: &str| value.to_lowercase().contains(&query);
        has(&item.text)
            || item.workspace.as_deref().is_some_and(has)
            || item.agent.as_deref().is_some_and(has)
            || item.host.as_deref().is_some_and(has)
    })
}

/// Appends a recovered closed draft's text into `existing` without losing what
/// the person already typed.
pub(in crate::chat) fn merge_recovered(existing: &str, draft: &str) -> String {
    if existing.trim().is_empty() {
        draft.to_owned()
    } else {
        format!("{existing}\n\n{draft}")
    }
}

impl SheprdWindow {
    fn endpoint_display_label(&self, index: usize) -> Option<String> {
        if self.endpoints.len() <= 1 {
            return None;
        }
        let endpoint = self.endpoints.get(index)?;
        let label = endpoint.label.trim();
        Some(if label.is_empty() {
            endpoint.id.clone()
        } else {
            label.to_owned()
        })
    }

    /// Best-effort workspace/worktree label for `place`, captured when a draft
    /// is written so closed or offline drafts still show where they came from.
    pub(super) fn draft_workspace_label(&self, place: &Place, cx: &App) -> Option<String> {
        match place {
            Place::Herdr { endpoint, pane } => {
                let index = self
                    .endpoints
                    .iter()
                    .position(|host| host.id == *endpoint)?;
                let snapshot = self.live_at(index).snapshot.as_deref()?;
                let workspace_id = snapshot
                    .panes
                    .iter()
                    .find(|known| known.pane_id == *pane)
                    .map(|known| known.workspace_id.as_str())
                    .or_else(|| {
                        snapshot
                            .agents
                            .iter()
                            .find(|agent| agent.pane_id == *pane)
                            .map(|agent| agent.workspace_id.as_str())
                    })?;
                snapshot
                    .workspaces
                    .iter()
                    .find(|workspace| workspace.workspace_id == workspace_id)
                    .map(|workspace| workspace.label.clone())
            }
            Place::Core { key } => {
                let (host, terminal) = core_pane::parse_key(key)?;
                let index = self.core_endpoint_index(&host)?;
                if let Some(cores) = self.listed_core_agents(index)
                    && let Some(core) = cores
                        .agents
                        .iter()
                        .find(|agent| agent.agent.pane == terminal.as_str())
                    && let Some((workspace, _)) = core.place()
                {
                    return Some(workspace.to_owned());
                }
                self.core_terminal_workspace_label(index, &terminal, cx)
                    .map(|(_, label)| label)
            }
        }
    }

    fn core_endpoint_index(&self, host: &Host) -> Option<usize> {
        match host {
            Host::Local => self.core_host(),
            Host::Remote(scope) => self
                .endpoints
                .iter()
                .position(|endpoint| crate::browser::scope(endpoint) == *scope),
        }
    }

    fn core_terminal_workspace_label(
        &self,
        index: usize,
        terminal: &TerminalId,
        cx: &App,
    ) -> Option<(String, String)> {
        let endpoint = self.endpoints.get(index)?;
        let local = self.core_host() == Some(index);
        let scope = crate::browser::scope(endpoint);
        let workspace_id = cx.try_global::<BrowserStore>().and_then(|store| {
            store.tabs().find_map(|tab| match &tab.location {
                Some(Location::CoreTerminal { panes, .. })
                    if if local {
                        tab.scope.is_local()
                    } else {
                        tab.scope == scope
                    } && panes.terminals().contains(&terminal) =>
                {
                    Some(tab.workspace_id.clone())
                }
                _ => None,
            })
        })?;
        let label = self
            .shown_sessions(index)
            .merged()
            .workspaces
            .iter()
            .find(|workspace| workspace.id == workspace_id)
            .map(|workspace| workspace.label.clone())
            .or_else(|| {
                self.live_at(index)
                    .snapshot
                    .as_deref()
                    .and_then(|snapshot| {
                        snapshot
                            .workspaces
                            .iter()
                            .find(|workspace| workspace.workspace_id == workspace_id)
                            .map(|workspace| workspace.label.clone())
                    })
            })
            .unwrap_or_else(|| workspace_id.clone());
        Some((workspace_id, label))
    }

    /// Resolves one saved draft against every configured endpoint's live
    /// Herdr 1 and Herdr 2 state, falling back to saved metadata if offline.
    fn resolve_draft(
        &self,
        draft: Draft,
        current_place: Option<&Place>,
        cx: &App,
    ) -> ResolvedDraft {
        let current = current_place.is_some_and(|place| *place == draft.place);
        match &draft.place {
            Place::Herdr { endpoint, pane } => {
                let endpoint = endpoint.clone();
                let pane = pane.clone();
                if let Some(index) = self.endpoints.iter().position(|host| host.id == endpoint) {
                    let host = self.endpoint_display_label(index);
                    if let Some(snapshot) = self.live_at(index).snapshot.as_deref() {
                        if let Some(agent) =
                            snapshot.agents.iter().find(|agent| agent.pane_id == pane)
                        {
                            let listed = Listed::Herdr1 { agent, snapshot };
                            let workspace = listed
                                .place()
                                .map(|(label, _)| label.to_owned())
                                .or_else(|| draft.workspace.clone());
                            let name = Some(listed.name().to_owned());
                            let target = listed.target();
                            let workspace_id = Some(agent.workspace_id.clone());
                            return ResolvedDraft {
                                place: draft.place,
                                text: draft.text,
                                workspace,
                                agent: name,
                                host,
                                updated_ms: draft.updated_ms,
                                current,
                                target: Some(DraftTarget::Listed {
                                    endpoint,
                                    workspace: workspace_id,
                                    target,
                                }),
                            };
                        }
                        if let Some(known) =
                            snapshot.panes.iter().find(|known| known.pane_id == pane)
                        {
                            let workspace = snapshot
                                .workspaces
                                .iter()
                                .find(|workspace| workspace.workspace_id == known.workspace_id)
                                .map(|workspace| workspace.label.clone())
                                .or_else(|| draft.workspace.clone());
                            return ResolvedDraft {
                                place: draft.place,
                                text: draft.text,
                                workspace,
                                agent: draft.agent,
                                host,
                                updated_ms: draft.updated_ms,
                                current,
                                target: Some(DraftTarget::HerdrPane {
                                    endpoint,
                                    workspace: Some(known.workspace_id.clone()),
                                    pane,
                                }),
                            };
                        }
                    }
                }
                ResolvedDraft {
                    place: draft.place,
                    text: draft.text,
                    workspace: draft.workspace,
                    agent: draft.agent,
                    host: None,
                    updated_ms: draft.updated_ms,
                    current,
                    target: None,
                }
            }
            Place::Core { key } => {
                if let Some((host_ref, terminal)) = core_pane::parse_key(key)
                    && let Some(index) = self.core_endpoint_index(&host_ref)
                {
                    let host = self.endpoint_display_label(index);
                    let endpoint = self.endpoints[index].id.clone();
                    if let Some(cores) = self.listed_core_agents(index)
                        && let Some(core) = cores
                            .agents
                            .iter()
                            .find(|agent| agent.agent.pane == terminal.as_str())
                    {
                        let listed = Listed::Core(*core);
                        let workspace = listed
                            .place()
                            .map(|(label, _)| label.to_owned())
                            .or_else(|| draft.workspace.clone());
                        let name = Some(listed.name().to_owned());
                        let workspace_id = Some(core.agent.workspace.clone());
                        let target = listed.target();
                        return ResolvedDraft {
                            place: draft.place,
                            text: draft.text,
                            workspace,
                            agent: name,
                            host,
                            updated_ms: draft.updated_ms,
                            current,
                            target: Some(DraftTarget::Listed {
                                endpoint,
                                workspace: workspace_id,
                                target,
                            }),
                        };
                    }
                    if let Some((workspace_id, workspace_label)) =
                        self.core_terminal_workspace_label(index, &terminal, cx)
                    {
                        return ResolvedDraft {
                            place: draft.place,
                            text: draft.text,
                            workspace: Some(workspace_label),
                            agent: draft.agent,
                            host,
                            updated_ms: draft.updated_ms,
                            current,
                            target: Some(DraftTarget::CoreTerminal {
                                endpoint_index: index,
                                workspace: Some(workspace_id),
                                terminal,
                            }),
                        };
                    }
                }
                ResolvedDraft {
                    place: draft.place,
                    text: draft.text,
                    workspace: draft.workspace,
                    agent: draft.agent,
                    host: None,
                    updated_ms: draft.updated_ms,
                    current,
                    target: None,
                }
            }
        }
    }

    /// All saved drafts for the popover, with drafts from other chats first
    /// (most recently edited first) and the current chat's draft last.
    pub(in crate::chat) fn chat_draft_items(&self, pane_id: &str, cx: &App) -> Vec<ResolvedDraft> {
        let current_place = self
            .chats
            .pane(pane_id)
            .and_then(|pane| self.chat_draft_place(&pane.target));
        let mut items: Vec<ResolvedDraft> = Drafts::list(cx)
            .into_iter()
            .map(|draft| self.resolve_draft(draft, current_place.as_ref(), cx))
            .collect();
        // Keep most-recent order within each group, placing other chats first.
        items.sort_by_key(|item| item.current);
        items
    }

    fn reveal_workspace_group(&mut self, workspace_id: &str, cx: &App) {
        if let Some(group) = self.sidebar_fold_key(workspace_id, cx) {
            if self.selected_endpoint == 0 {
                self.collapsed_repos.remove(&group);
            } else if let Some(endpoint) = self.endpoints.get_mut(self.selected_endpoint) {
                endpoint.collapsed_repos.remove(&group);
            }
        }
    }

    /// Opens `place`: switches automatically to its host, worktree, tab, and
    /// pane when live; recovers its text into the current composer when closed.
    pub(in crate::chat) fn open_chat_draft(
        &mut self,
        pane_id: &str,
        place: &Place,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let items = self.chat_draft_items(pane_id, cx);
        let Some(item) = items.into_iter().find(|item| item.place == *place) else {
            return;
        };
        if self
            .chats
            .pane(pane_id)
            .is_some_and(|pane| pane.menu == Some(Menu::Drafts))
        {
            self.toggle_chat_menu(pane_id, Menu::Drafts, window, cx);
        }
        if item.current {
            if let Some(focus) = self
                .chats
                .pane(pane_id)
                .and_then(|pane| pane.composer.as_ref())
                .map(|input| input.read(cx).focus.clone())
            {
                window.focus(&focus, cx);
            }
            return;
        }
        match item.target {
            Some(DraftTarget::Listed {
                endpoint,
                workspace,
                target,
            }) => {
                self.open_listed_agent(&endpoint, &target, window, cx);
                if let AgentTarget::Pane(pane) = &target {
                    self.reveal_herdr_pane(pane);
                }
                if let Some(workspace) = workspace {
                    self.reveal_workspace_group(&workspace, cx);
                }
                cx.notify();
            }
            Some(DraftTarget::HerdrPane {
                endpoint,
                workspace,
                pane,
            }) => {
                if self.navigate_endpoint(&endpoint, crate::NavigationTarget::Pane(&pane), cx) {
                    self.reveal_herdr_pane(&pane);
                    if let Some(workspace) = workspace {
                        self.reveal_workspace_group(&workspace, cx);
                    }
                    window.focus(&self.focus, cx);
                    cx.notify();
                }
            }
            Some(DraftTarget::CoreTerminal {
                endpoint_index,
                workspace,
                terminal,
            }) => {
                if self.show_core_terminal_on(endpoint_index, &terminal, window, cx) {
                    if let Some(workspace) = workspace {
                        self.reveal_workspace_group(&workspace, cx);
                    }
                    cx.notify();
                }
            }
            None => {
                // The original pane is gone: recover the draft without clobbering
                // an in-progress sign-in code field. Update Drafts atomically
                // before writing into the composer so freeing the source slot
                // happens before saving the destination (avoiding eviction at
                // MAX_DRAFTS) and keeping the source if the merged draft exceeds
                // MAX_TEXT_BYTES.
                let asking_code = self
                    .chats
                    .pane(pane_id)
                    .is_some_and(super::super::view::sign_in::wants_code);
                if asking_code {
                    let next = {
                        let Some(pane) = self.chats.pane(pane_id) else {
                            return;
                        };
                        merge_recovered(pane.sign_in.held(), &item.text)
                    };
                    self.recover_chat_draft(pane_id, &item.place, &next, cx);
                    if let Some(pane) = self.chats.pane_mut(pane_id) {
                        pane.sign_in.set_held(next);
                    }
                    cx.notify();
                    return;
                }
                let Some(input) = self
                    .chats
                    .pane(pane_id)
                    .and_then(|pane| pane.composer.clone())
                else {
                    return;
                };
                let next = merge_recovered(input.read(cx).text(), &item.text)
                    .replace("\r\n", "\n")
                    .replace('\r', "\n");
                self.recover_chat_draft(pane_id, &item.place, &next, cx);
                input.update(cx, |input, cx| input.set_text_at(&next, next.len(), cx));
                if let Some(pane) = self.chats.pane_mut(pane_id) {
                    pane.send = pane.send_button(&next);
                }
                let focus = input.read(cx).focus.clone();
                window.focus(&focus, cx);
                self.redraw_terminal(cx);
                cx.notify();
            }
        }
    }

    /// Atomically recovers `source` into `pane_id`'s draft slot, freeing
    /// `source` before writing `pane_id` so full-capacity stores do not evict
    /// an unrelated oldest draft.
    fn recover_chat_draft(&mut self, pane_id: &str, source: &Place, text: &str, cx: &mut App) {
        let Some(pane) = self.chats.pane(pane_id) else {
            return;
        };
        let Some(place) = self.chat_draft_place(&pane.target) else {
            return;
        };
        let chat = pane.target.endpoint.as_str().to_owned();
        let meta = super::DraftMeta {
            agent: Some(pane.session.agent().to_owned()),
            workspace: self.draft_workspace_label(&place, cx),
            updated_ms: Some(super::super::now_ms()),
        };
        let seen = Drafts::recover_into(cx, source, &place, &chat, text, pane.draft_seen, meta);
        if let Some(pane) = self.chats.pane_mut(pane_id) {
            pane.draft_seen = seen;
        }
    }

    /// Picks the first draft matching `query` when pressing Enter in the
    /// drafts popover's search field.
    pub(in crate::chat) fn pick_first_chat_draft(
        &mut self,
        pane_id: &str,
        query: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let items = self.chat_draft_items(pane_id, cx);
        let Some(place) = matching(&items, query)
            .next()
            .map(|item| item.place.clone())
        else {
            return;
        };
        self.open_chat_draft(pane_id, &place, window, cx);
    }

    /// Discards the draft at `place`, clearing its composer (or held draft
    /// while sign-in is asking for a code) if attached in this window so both
    /// the editor and the draft store stay in sync.
    pub(in crate::chat) fn discard_chat_draft(&mut self, place: &Place, cx: &mut Context<Self>) {
        let attached = self.chats.panes().find_map(|pane| {
            let matches = self.chat_draft_place(&pane.target).as_ref() == Some(place);
            matches.then(|| {
                (
                    pane.target.pane_id.clone(),
                    super::super::view::sign_in::wants_code(pane),
                    pane.composer.clone(),
                )
            })
        });
        if let Some((pane_id, asking_code, composer)) = attached {
            if asking_code {
                // Keep whatever authentication code the user is typing in the
                // composer, and clear only the held draft set aside for sign-in.
                if let Some(pane) = self.chats.pane_mut(&pane_id) {
                    pane.sign_in.clear_held();
                    pane.draft_seen = None;
                }
                Drafts::remove(cx, place);
            } else if let Some(composer) = composer {
                composer.update(cx, |input, cx| input.clear(cx));
                if let Some(pane) = self.chats.pane_mut(&pane_id) {
                    pane.send = pane.send_button("");
                }
                // In case the stored draft was newer than `draft_seen`, ensure removal.
                Drafts::remove(cx, place);
            } else {
                Drafts::remove(cx, place);
            }
        } else {
            Drafts::remove(cx, place);
        }
        cx.notify();
    }
}
